//! MCP tool arguments still name a teammate by name or by id. Resolution happens
//! at that boundary, inside one explicit scope, and the stored task keeps an id.

use crossagents_core::{AgentClaim, ClaimRole, EventKind, MessageId, RunStatus};
use serde_json::json;

use super::tests_helpers::{Fixture, agent, spec};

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
    f.store
        .claim_agent(&AgentClaim::new(
            f.lead.id,
            f.run.id,
            None,
            ClaimRole::Lead,
            false,
        ))
        .await
        .unwrap();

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
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.retain(|id| *id != f.max.id);
    f.store.update_work(&work).await.unwrap();
    // The work roster is persisted before the open round's configuration is refreshed.
    for assignee in [json!("Max"), json!(f.max.id)] {
        let err = f.orchestrator.call_tool(&f.lead, "task_create", json!({
            "tasks": [{"key": "a", "title": "a", "spec": spec("do a", &["a/"]), "assignee": assignee}]
        })).await.unwrap_err();
        assert!(err.to_string().contains("no teammate named"), "{err}");
    }
    assert!(f.store.list_tasks(f.run.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn two_namesakes_on_the_same_roster_require_an_agent_id() {
    let f = Fixture::new().await;
    let twin = agent(" Rex ", &f.run.repo);
    f.store.insert_team_agent(&twin).await.unwrap();
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.push(twin.id);
    f.store.update_work(&work).await.unwrap();

    let input = |assignee| json!({
        "tasks": [{"key": "a", "title": "a", "spec": spec("do a", &["a/"]), "assignee": assignee}]
    });
    let err = f.orchestrator
        .call_tool(&f.lead, "task_create", input(json!("Rex")))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("names 2 teammates"), "{err}");
    assert!(f.store.list_tasks(f.run.id).await.unwrap().is_empty());
    f.orchestrator
        .call_tool(&f.lead, "task_create", input(json!(twin.id)))
        .await
        .unwrap();
    assert_eq!(f.task_by_key("a").await.assignee, Some(twin.id));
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
