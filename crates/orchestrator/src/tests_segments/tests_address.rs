//! MCP tool arguments still name a teammate by name or by id. Resolution happens
//! at that boundary, inside one explicit scope, and the stored task keeps an id.

use crossagents_core::{ClaimRole, EventKind, MessageId, RunStatus, TaskStatus};
use serde_json::json;

use super::tests_helpers::{Fixture, agent, planned, spec};

#[tokio::test]
async fn worker_reporting_guide_matches_the_public_tool_contract() {
    let f = Fixture::new().await;
    f.create(json!([
        planned("a", f.rex.id, &["a/"]),
        planned("b", f.max.id, &["b/"])
    ]))
    .await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;

    // The same listing the hub serves to MCP clients, with the worker's live claim.
    let tools = f.orchestrator.tools_for(&f.rex).await;
    let schema = |name: &str| &tools.iter().find(|tool| tool.name == name).unwrap().input_schema;
    let progress = schema("task_progress");
    assert_eq!(progress["required"], json!(["task", "text"]));
    assert!(progress["properties"].get("task_id").is_none());
    for name in ["task_complete", "task_fail", "task_ask"] {
        assert!(schema(name)["required"]
            .as_array()
            .unwrap()
            .contains(&json!("task_id")));
        assert!(schema(name)["properties"].get("task").is_none());
    }
    let guide = crate::protocol::agent_guide(Some(&f.orchestrator), &f.rex).await;
    assert!(
        guide.contains("`task_progress` with `task` and `text`"),
        "{guide}"
    );
    assert!(guide.contains("use `task_id`"), "{guide}");

    let validator = jsonschema::validator_for(progress).unwrap();
    for reference in [task.id.to_string(), "a".into(), "#a".into()] {
        let input = json!({"task": reference, "text": "working"});
        assert!(validator.is_valid(&input));
        assert_eq!(
            f.orchestrator
                .call_tool(&f.rex, "task_progress", input)
                .await
                .unwrap(),
            json!({"recorded": true})
        );
    }
    for input in [
        json!({"task_id": task.id, "text": "wrong"}),
        json!({"task": task.id}),
    ] {
        assert!(!validator.is_valid(&input));
        assert!(f.orchestrator.call_tool(&f.rex, "task_progress", input).await.is_err());
    }
    assert!(f.orchestrator.tools_for(&f.ivy).await.iter().all(|tool| tool.name != "task_progress"));
    assert!(f.orchestrator.tools_for(&f.max).await.iter().any(|tool| tool.name == "task_progress"));
    let error = f.orchestrator
        .call_tool(&f.max, "task_progress", json!({"task": task.id, "text": "wrong"}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("not assigned to you"), "{error}");
    assert_eq!(f.task_by_key("a").await.progress.as_deref(), Some("working"));
}

#[tokio::test]
async fn plan_and_create_publish_the_same_key_constraints_they_enforce() {
    for name in ["plan_submit", "task_create"] {
        let f = Fixture::new().await;
        f.claim_lead().await;
        if name == "plan_submit" {
            let mut run = f.store.get_run(f.run.id).await.unwrap();
            run.status = RunStatus::Planning;
            f.store.update_run(&run).await.unwrap();
        }
        let tools = f.orchestrator.tools_for(&f.lead).await;
        let tool = tools.iter().find(|tool| tool.name == name).unwrap();
        let item = &tool.input_schema["properties"]["tasks"]["items"];
        let key_schema = &item["properties"]["key"];
        assert_eq!(key_schema["minLength"], 1);
        assert_eq!(key_schema["maxLength"], 24);
        assert!(key_schema["pattern"].is_string());
        let assignment = item["properties"]["assignee"]["description"].as_str().unwrap();
        assert!(assignment.contains("automatically"));
        assert!(!assignment.contains("omit for the default worker"));
        assert!(tool.description.contains("automatically"));
        let guide = crate::protocol::agent_guide(Some(&f.orchestrator), &f.lead).await;
        assert!(guide.contains("omit `assignee` to let the hub choose"), "{guide}");

        let validator = jsonschema::validator_for(&tool.input_schema).unwrap();
        let task = |key: &str| {
            let scope = format!("src/{key}/");
            json!({"key": key, "title": "task", "spec": spec("do it", &[scope.as_str()])})
        };
        let too_long = "a".repeat(25);
        for key in [
            "", too_long.as_str(), "Upper", "under_score", "a/b", "a\n", "中文", "a b", "targets",
        ] {
            let input = json!({"tasks": [task(key)]});
            assert!(!validator.is_valid(&input), "{name} schema admitted {key:?}");
            let error = f.orchestrator.call_tool(&f.lead, name, input).await.unwrap_err();
            assert!(error.to_string().contains("task key"), "{name}: {key:?}: {error}");
            assert!(f.store.list_tasks(f.run.id).await.unwrap().is_empty());
            assert!(f.store.get_run(f.run.id).await.unwrap().plan.is_empty());
        }

        let longest = "a".repeat(24);
        let mut waiting = task("waiting");
        waiting["depends_on"] = json!(["a"]);
        let input = json!({"tasks": [task("a"), task("-0z9"), task(&longest), waiting]});
        assert!(validator.is_valid(&input), "{name} schema refused valid boundary keys");
        f.orchestrator.call_tool(&f.lead, name, input).await.unwrap();
        let tasks = f.store.list_tasks(f.run.id).await.unwrap();
        assert_eq!(tasks.len(), 4);
        let mut assigned = std::collections::HashSet::new();
        for key in ["a", "-0z9", longest.as_str()] {
            let task = f.task_by_key(key).await;
            assert_eq!(task.status, TaskStatus::Running, "{name}: {task:?}");
            let worker = task.assignee.expect("the scheduler selected a worker");
            assert_eq!(task.worker_template, Some(worker), "{name}: {task:?}");
            assert!(
                assigned.insert(worker),
                "{name}: duplicate worker for {task:?}"
            );
            let claim = f.claim_of(worker).await.unwrap();
            assert_eq!(
                (claim.run_id, claim.task_id, claim.role),
                (f.run.id, Some(task.id), ClaimRole::Worker)
            );
        }
        assert_eq!(
            assigned,
            f.run.config.team.iter().copied().collect::<std::collections::HashSet<_>>()
        );

        // Automatic assignment stays unset until a task actually starts.
        let waiting = f.task_by_key("waiting").await;
        assert_eq!(
            (waiting.status, waiting.assignee, waiting.worker_template),
            (TaskStatus::Pending, None, None)
        );
        let run = f.store.get_run(f.run.id).await.unwrap();
        assert_eq!(run.status, RunStatus::Running);
        if name == "plan_submit" {
            // The submitted plan still records the lead's original, automatic choice.
            assert_eq!(run.plan.len(), tasks.len());
            assert!(run.plan.iter().all(|task| task.assignee.is_none()));
        }
    }
}

fn input_event(id: crossagents_core::AgentId, text: &str) -> EventKind {
    EventKind::AgentInput {
        id,
        message_id: MessageId::new(),
        text: text.into(),
        queued: false,
        from: None,
        reply_to: None,
        thread: None,
        reply_excerpt: None,
        attachments: Vec::new(),
        notices: Vec::new(),
        queued_reason: None,
    }
}

#[tokio::test]
async fn plan_submit_and_task_create_resolve_a_unique_name_and_refuse_anyone_else() {
    let f = Fixture::new().await;
    // SQLite enforces case-insensitive names, but the tool also trims whitespace.
    // These distinct stored names are therefore namesakes at the tool boundary.
    let namesake = agent(" Rex ", &f.run.repo);
    let other_lead = agent("Other lead", &f.run.repo);
    let twins = [
        agent(" Ivy ", &f.run.repo),
        agent(" Max ", &f.run.repo),
        agent(" Ada ", &f.run.repo),
    ];
    for a in [&namesake, &other_lead].into_iter().chain(&twins) {
        f.store.insert_team_agent(a).await.unwrap();
    }
    let mut other_work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    other_work.id = crossagents_core::WorkId::new();
    other_work.lead = other_lead.id;
    other_work.team = vec![namesake.id];
    other_work.team.extend(twins.iter().map(|a| a.id));
    f.store.insert_work(&other_work).await.unwrap();
    let mut planning = f.store.get_run(f.run.id).await.unwrap();
    planning.status = RunStatus::Planning;
    f.store.update_run(&planning).await.unwrap();
    f.claim_lead().await;

    let tasks = json!([{
        "key": "a",
        "title": "task a",
        "assignee": "Rex",
        "reviewer": "ivy",
        "spec": {
            "goal": "do a",
            "scope": { "allow": ["a/"] },
            "next": "Max",
            "on_reject": "Ivy"
        }
    }]);
    f.orchestrator
        .call_tool(&f.lead, "plan_submit", json!({"tasks": tasks}))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    let task = f.task_by_key("a").await;
    assert_eq!(task.worker_template, Some(f.rex.id), "{task:?}");
    assert_eq!(task.assignee, Some(f.rex.id), "{task:?}");
    assert_eq!(task.reviewer_template, Some(f.ivy.id), "{task:?}");
    assert_eq!(task.spec.next, Some(f.max.id.to_string()));
    assert_eq!(task.spec.on_reject, Some(f.ivy.id.to_string()));
    let preview = f.orchestrator.handoff_preview(&f.run, &task).await.unwrap();
    assert_eq!(preview["next"]["who"], "Max", "{preview}");
    assert!(
        preview["on_reject"]["who"]
            .as_str()
            .unwrap_or("")
            .contains("Ivy"),
        "{preview}"
    );

    // The lead, by name, and a teammate whose name differs only by case.
    f.orchestrator
        .call_tool(
            &f.lead,
            "task_create",
            json!({
                "tasks": [{
                    "key": "b",
                    "title": "task b",
                    "assignee": "ada",
                    "spec": {"goal": "do b", "scope": {"allow": ["b/"]}, "next": "a"}
                }]
            }),
        )
        .await
        .unwrap();
    assert_eq!(f.task_by_key("b").await.worker_template, Some(f.lead.id));

    f.orchestrator
        .call_tool(
            &f.lead,
            "task_assign",
            json!({ "task": "a", "to": "max", "reason": "Rex is needed elsewhere" }),
        )
        .await
        .unwrap();
    assert_eq!(f.task_by_key("a").await.assignee, Some(f.max.id));

    let err = f
        .orchestrator
        .call_tool(
            &f.lead,
            "task_assign",
            json!({"task": "a", "to": namesake.id}),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not on this run's team"), "{err}");
    assert_eq!(f.task_by_key("a").await.assignee, Some(f.max.id));

    let stranger = agent("Zed", &f.run.repo);
    f.store.insert_agent(&stranger).await.unwrap();
    let err = f
        .orchestrator
        .call_tool(
            &f.lead,
            "task_create",
            json!({
                "tasks": [{
                    "key": "z",
                    "title": "task z",
                    "assignee": "Zed",
                    "spec": spec("do z", &["z/"])
                }]
            }),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no teammate named"), "{err}");

    let err = f
        .orchestrator
        .call_tool(
            &f.lead,
            "task_create",
            json!({
                "tasks": [{
                    "key": "g",
                    "title": "task g",
                    "assignee": "Rex",
                    "spec": {
                        "goal": "do g",
                        "scope": { "allow": ["g/"] },
                        "next": "Ghost"
                    }
                }]
            }),
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("names no task and no session"),
        "{err}"
    );

    f.store.rename_agent(f.max.id, "Nora", crossagents_core::NameSource::Chosen).await.unwrap();
    let replacement = agent("Max", &f.run.repo);
    f.store.insert_agent(&replacement).await.unwrap();
    let preview = f.orchestrator.handoff_preview(&f.run, &task).await.unwrap();
    assert_eq!(preview["next"]["who"], "Nora", "{preview}");
}

#[tokio::test]
async fn removed_roster_members_cannot_be_addressed_by_a_stale_round() {
    let f = Fixture::new().await;
    f.claim_lead().await;
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.retain(|id| *id != f.max.id);
    f.store.update_work(&work).await.unwrap();
    // The work roster is persisted before the open round's configuration is refreshed.
    let stale = f.store.get_run(f.run.id).await.unwrap();
    assert!(stale.config.team.contains(&f.max.id));
    assert_eq!(f.store.team_work(f.max.id).await.unwrap(), Some(work.id));
    for assignee in [json!("Max"), json!(f.max.id)] {
        let err = f.orchestrator.call_tool(&f.lead, "task_create", json!({
            "tasks": [{"key": "a", "title": "a", "spec": spec("do a", &["a/"]), "assignee": assignee}]
        })).await.unwrap_err();
        assert!(err.to_string().contains("no teammate named"), "{err}");
    }
    assert!(f.store.list_tasks(f.run.id).await.unwrap().is_empty());
    assert!(f.claim_of(f.max.id).await.is_none());
}

#[tokio::test]
async fn two_namesakes_on_the_same_roster_require_an_agent_id() {
    let f = Fixture::new().await;
    f.claim_lead().await;
    let twin = agent(" Rex ", &f.run.repo);
    f.store.insert_team_agent(&twin).await.unwrap();
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.push(twin.id);
    f.store.update_work(&work).await.unwrap();

    let input = |key: &str, assignee| {
        let scope = format!("{key}/");
        json!({
            "tasks": [{"key": key, "title": key, "spec": spec("do it", &[scope.as_str()]), "assignee": assignee}]
        })
    };
    let err = f.orchestrator
        .call_tool(&f.lead, "task_create", input("a", json!("Rex")))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("names 2 teammates"), "{err}");
    assert!(f.store.list_tasks(f.run.id).await.unwrap().is_empty());
    for (key, id) in [("a", twin.id), ("b", f.rex.id)] {
        f.orchestrator
            .call_tool(&f.lead, "task_create", input(key, json!(id)))
            .await
            .unwrap();
        let task = f.task_by_key(key).await;
        assert_eq!(
            (task.status, task.worker_template, task.assignee),
            (TaskStatus::Running, Some(id), Some(id))
        );
    }
}

#[tokio::test]
async fn messages_sessions_and_watches_resolve_a_name_inside_one_scope() {
    let f = Fixture::new().await;
    f.store
        .insert_agent(&agent(" Rex ", &f.run.repo))
        .await
        .unwrap();
    f.store
        .append_event(input_event(f.rex.id, "the port is 4471"))
        .await
        .unwrap();

    let sent = f
        .orchestrator
        .call_tool(
            &f.lead,
            "agent_send",
            json!({ "to": "Rex", "text": "ping from the lead" }),
        )
        .await
        .unwrap();
    assert_eq!(sent["messages"][0]["to"], "Rex", "{sent}");
    let delivered = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let delivered = f.host.sent_to(f.rex.id).await;
            if delivered
                .iter()
                .any(|text| text.contains("ping from the lead"))
            {
                return delivered;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the message is delivered to Rex");
    assert!(
        delivered
            .iter()
            .any(|text| text.contains("ping from the lead")),
        "{delivered:?}"
    );

    let read = f
        .orchestrator
        .call_tool(&f.lead, "session_read", json!({ "agent": "rex" }))
        .await
        .unwrap();
    assert_eq!(read["agent_id"], json!(f.rex.id), "{read}");
    assert_eq!(read["agent_name"], "Rex", "{read}");
    assert!(
        read["turns"][0]["input"].as_str().unwrap().contains("4471"),
        "{read}"
    );

    let found = f
        .orchestrator
        .call_tool(
            &f.lead,
            "session_search",
            json!({ "query": "4471", "agent": "Rex" }),
        )
        .await
        .unwrap();
    assert!(found["count"].as_u64().unwrap() >= 1, "{found}");
    assert_eq!(found["hits"][0]["agent_id"], json!(f.rex.id), "{found}");

    let watch = f
        .orchestrator
        .call_tool(&f.lead, "watch", json!({ "agent": "Rex", "on": ["done"] }))
        .await
        .unwrap();
    assert_eq!(
        watch["watch"]["target"]["agent_id"],
        json!(f.rex.id),
        "{watch}"
    );

    let detail = f
        .orchestrator
        .call_tool(&f.lead, "agent_get", json!({ "name": "max" }))
        .await
        .unwrap();
    assert_eq!(detail["name"], "Max", "{detail}");

    let mut outsider = agent("Zed", &f.run.repo);
    outsider.home = f.run.repo.join("other-workspace");
    f.store.insert_agent(&outsider).await.unwrap();

    for (tool, input) in [
        (
            "agent_send",
            json!({ "to": "Zed", "text": "should not arrive" }),
        ),
        (
            "agent_send",
            json!({ "to": outsider.id, "text": "nor by id" }),
        ),
        ("session_read", json!({ "agent": "Zed" })),
        ("session_read", json!({ "agent": outsider.id })),
        ("session_search", json!({ "query": "4471", "agent": "Zed" })),
        ("watch", json!({ "agent": outsider.id, "on": ["idle"] })),
        ("agent_get", json!({ "name": "Zed" })),
    ] {
        let err = f
            .orchestrator
            .call_tool(&f.lead, tool, input)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("not in your work group"),
            "{tool}: {err}"
        );
    }
    assert!(
        f.host.sent_to(outsider.id).await.is_empty(),
        "an outsider must not be messaged"
    );
}

#[tokio::test]
async fn a_multi_recipient_message_with_an_outsider_sends_nothing() {
    let f = Fixture::new().await;
    let mut outsider = agent("Zed", &f.run.repo);
    outsider.home = f.run.repo.join("other-workspace");
    f.store.insert_agent(&outsider).await.unwrap();

    let input = json!({"to": ["Rex", "Zed"], "text": "only after all recipients are approved"});
    assert!(
        f.orchestrator
            .call_tool(&f.lead, "agent_send", input)
            .await
            .is_err()
    );
    let next = f
        .orchestrator
        .call_tool(
            &f.lead,
            "agent_send",
            json!({"to": "Rex", "text": "only after all recipients are approved"}),
        )
        .await
        .unwrap();
    assert_eq!(next["repeated"], false, "{next}");
}

#[tokio::test]
async fn stale_roster_cannot_start_pending_tasks_for_a_removed_member() {
    let f = Fixture::with_git().await;
    f.claim_lead().await;
    f.create(json!([
        {"key": "a", "title": "a", "assignee": f.rex.id, "spec": spec("hold", &["a/"])},
        {"key": "b", "title": "b", "assignee": f.rex.id, "depends_on": ["a"], "spec": spec("explicit", &["b/"])},
        {"key": "c", "title": "c", "depends_on": ["a"], "spec": spec("automatic", &["c/"])}
    ])).await;
    let a = f.task_by_key("a").await;
    let dir = a.worktree.as_ref().unwrap().join("a");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("result"), "done").unwrap();
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.retain(|id| *id != f.rex.id);
    f.store.update_work(&work).await.unwrap();

    assert_eq!(f.claim_of(f.rex.id).await.unwrap().task_id, Some(a.id));
    // The in-flight worker may report after removal.
    f.orchestrator.complete(&f.rex, a.id, "done".into()).await.unwrap();
    f.until("a", TaskStatus::Passed).await;
    let accepted = f.orchestrator.call_tool(&f.lead, "task_accept", json!({
        "task": "a", "force": true, "reason": "no checks"
    })).await.unwrap();
    assert_eq!(accepted["merged"], true, "{accepted}");
    assert!(f.orchestrator.integration_path(&f.run).join("a/result").is_file());
    let mut stale = f.store.get_run(f.run.id).await.unwrap();
    assert_eq!(stale.config.worker, f.rex.id);
    assert!(stale.config.team.contains(&f.rex.id));
    f.orchestrator.schedule(&mut stale).await.unwrap();

    let b = f.task_by_key("b").await;
    assert_eq!((b.status, b.assignee, b.worker_template),
        (TaskStatus::Pending, None, Some(f.rex.id)));
    assert!(b.progress.as_deref().unwrap().contains("task_assign"), "{b:?}");
    let c = f.task_by_key("c").await;
    assert_eq!(c.status, TaskStatus::Running);
    assert!(work.team.contains(&c.assignee.unwrap()));
    assert!(f.claim_of(f.rex.id).await.is_none());
    let notices = f.host.notices.lock().await.clone();
    assert!(!notices.iter().any(|n| n.starts_with("#b 交给")));
    let actual = f.store.get_agent(c.assignee.unwrap()).await.unwrap();
    assert!(notices.iter().any(|n| n.starts_with(&format!("#c 交给 {}", actual.name))));
}

#[tokio::test]
async fn a_removed_reviewer_cannot_start_a_new_review() {
    let f = Fixture::new().await;
    f.claim_lead().await;
    f.create(json!([{
        "key": "a", "title": "a", "assignee": f.rex.id, "reviewer": f.ivy.id,
        "spec": spec("do a", &["a/"])
    }])).await;
    let a = f.task_by_key("a").await;
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.retain(|id| *id != f.ivy.id);
    f.store.update_work(&work).await.unwrap();
    f.orchestrator.complete(&f.rex, a.id, "done".into()).await.unwrap();
    f.until("a", TaskStatus::Passed).await;
    assert!(f.claim_of(f.ivy.id).await.is_none());

    let err = f.orchestrator.call_tool(&f.lead, "review_request", json!({"task":"a"}))
        .await.unwrap_err();
    assert!(err.to_string().contains("not on this run's team"), "{err}");
    assert!(f.claim_of(f.ivy.id).await.is_none());
}

#[tokio::test]
async fn a_removed_workers_stalled_claim_can_resume_only_its_own_segment() {
    let f = Fixture::new().await;
    f.claim_lead().await;
    f.create(json!([
        {"key": "a", "title": "a", "assignee": f.rex.id, "spec": spec("hold", &["a/"])},
        {"key": "b", "title": "b", "assignee": f.rex.id, "depends_on": ["a"], "spec": spec("wait", &["b/"])}
    ])).await;
    let mut a = f.task_by_key("a").await;
    let claim = f.claim_of(f.rex.id).await.unwrap();
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.retain(|id| *id != f.rex.id);
    f.store.update_work(&work).await.unwrap();
    a.status = TaskStatus::Stalled;
    f.store.update_task(&a).await.unwrap();

    for (key, fresh) in [("a", true), ("b", false)] {
        let err = f.orchestrator.call_tool(&f.lead, "task_assign", json!({
            "task": key, "to": f.rex.id, "fresh": fresh
        })).await.unwrap_err();
        assert!(err.to_string().contains("not on this run's team"), "{err}");
        assert_eq!(f.claim_of(f.rex.id).await, Some(claim.clone()));
    }

    f.orchestrator.call_tool(&f.lead, "task_assign", json!({
        "task": "a", "to": "Rex", "fresh": false
    })).await.unwrap();
    let mut resumed = f.task_by_key("a").await;
    assert_eq!((resumed.status, resumed.assignee), (TaskStatus::Running, Some(f.rex.id)));
    assert_eq!(f.claim_of(f.rex.id).await, Some(claim));
    assert_eq!(resumed.handoffs, a.handoffs);
    assert_eq!(f.host.segments().await.len(), 1);

    // An assignee field by itself cannot grant a new claim after removal.
    assert!(f.store.release_agent(f.rex.id, f.run.id).await.unwrap());
    resumed.status = TaskStatus::Stalled;
    f.store.update_task(&resumed).await.unwrap();
    let err = f.orchestrator.call_tool(&f.lead, "task_assign", json!({
        "task": "a", "to": f.rex.id, "fresh": false
    })).await.unwrap_err();
    assert!(err.to_string().contains("not on this run's team"), "{err}");
    assert!(f.claim_of(f.rex.id).await.is_none());
}
