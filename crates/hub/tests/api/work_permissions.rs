//! Work permission choices and their effects on admitted members.
use super::TestHub;
use crossagents_hub::HubConfig;
use serde_json::{Value, json};

#[tokio::test]
async fn team_permission_is_a_persisted_work_choice() {
    use crossagents_core::{Agent, Work, WorkId};
    use reqwest::StatusCode;

    let t = TestHub::start().await;
    let lead: Agent = t.create_team("permission-lead").await.json().await.unwrap();
    let first: Agent = t
        .create_team("permission-first")
        .await
        .json()
        .await
        .unwrap();
    let second: Agent = t
        .create_team("permission-second")
        .await
        .json()
        .await
        .unwrap();
    let solo: Agent = t.create("permission-solo").await.json().await.unwrap();
    let store = t.hub.bus.store();
    store
        .update_agent_config(
            first.id,
            &json!({"permission":"bypass", "account":"original"}),
        )
        .await
        .unwrap();
    store
        .update_agent_config(second.id, &json!({"permission":"deny"}))
        .await
        .unwrap();
    let now = chrono::Utc::now();
    let work = Work {
        id: WorkId::new(),
        title: "permissions".into(),
        repo: lead.home.clone(),
        lead: lead.id,
        team: vec![first.id, second.id],
        team_permission: None,
        created_at: now,
        updated_at: now,
        archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    let path = format!("/v1/works/{}/team-permission", work.id);
    let put = |body: Value| {
        t.client
            .put(t.url(&path))
            .bearer_auth(&t.hub.token)
            .json(&body)
            .send()
    };
    let agent_token = t.hub.issue_agent_token(lead.id).await;
    for bearer in [&t.hub.read_token, &agent_token] {
        let response = t
            .client
            .put(t.url(&path))
            .bearer_auth(bearer)
            .json(&json!({"permission":"bypass"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(
        put(json!({})).await.unwrap().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        put(json!({"permission":"guard"})).await.unwrap().status(),
        StatusCode::OK
    );
    let work: Work = t
        .get(&format!("/v1/works/{}", work.id))
        .send()
        .await
        .unwrap()
        .json::<crossagents_api_types::WorkDetail>()
        .await
        .unwrap()
        .work;
    assert_eq!(
        work.team_permission,
        Some(crossagents_core::driver::TeamPermission::Guard)
    );
    for member in [first.id, second.id] {
        assert_eq!(
            store.get_agent(member).await.unwrap().config["permission"],
            "guard"
        );
    }
    assert_eq!(
        store.get_agent(first.id).await.unwrap().config["account"],
        "original"
    );
    for independent in [lead.id, solo.id] {
        assert!(
            store
                .get_agent(independent)
                .await
                .unwrap()
                .config
                .get("permission")
                .is_none()
        );
    }
    // A selected group cannot have its shared choice changed through one agent.
    let response = t
        .post(&format!("/v1/agents/{}/settings", first.id))
        .json(&json!({"permission":"bypass"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let added: Agent = t
        .create_team("permission-added")
        .await
        .json()
        .await
        .unwrap();
    let add = t
        .client
        .put(t.url(&format!("/v1/works/{}/team", work.id)))
        .bearer_auth(&t.hub.token)
        .json(&json!({"members":[first.id, second.id, added.id]}))
        .send();
    let (added_response, permission_response) =
        tokio::join!(add, put(json!({"permission":"deny"})));
    added_response.unwrap().error_for_status().unwrap();
    permission_response.unwrap().error_for_status().unwrap();
    for member in [first.id, second.id, added.id] {
        assert_eq!(
            store.get_agent(member).await.unwrap().config["permission"],
            "deny"
        );
    }
    let response = put(json!({"permission":null}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        response.json::<Work>().await.unwrap().team_permission,
        Some(crossagents_core::driver::TeamPermission::Default)
    );
    for member in [first.id, second.id, added.id] {
        assert!(
            store
                .get_agent(member)
                .await
                .unwrap()
                .config
                .get("permission")
                .is_none()
        );
    }
    let id = work.id;
    let TestHub {
        hub, paths, _home, ..
    } = t;
    hub.shutdown();
    hub.wait().await.unwrap();
    let restarted = crossagents_hub::start(HubConfig::new(paths, 0))
        .await
        .unwrap();
    assert_eq!(
        restarted
            .bus
            .store()
            .get_work(id)
            .await
            .unwrap()
            .team_permission,
        Some(crossagents_core::driver::TeamPermission::Default)
    );
    assert!(
        restarted
            .bus
            .store()
            .get_agent(added.id)
            .await
            .unwrap()
            .config
            .get("permission")
            .is_none()
    );
    restarted.shutdown();
    restarted.wait().await.unwrap();
}

#[tokio::test]
async fn creating_work_with_explicit_default_ignores_staged_worker_overrides() {
    use crossagents_core::driver::TeamPermission;
    use serde_json::json;

    let t = TestHub::start_with_registered_mock().await;
    let lead = t.create_staged_mock("default-lead", true).await;
    let worker = t.create_staged_mock("default-worker", true).await;
    let reviewer = t.create_staged_mock("default-reviewer", true).await;
    for (id, permission) in [
        (lead.id, "deny"),
        (worker.id, "guard"),
        (reviewer.id, "deny"),
    ] {
        t.post(&format!("/v1/agents/{id}/settings"))
            .json(&json!({"permission":permission}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    let response = t
        .post_expect(
            "/v1/works",
            json!({
                "planner": lead.id, "worker": worker.id, "reviewer": reviewer.id,
                "request": "Prepare the group.", "team_permission": "default"
            }),
            201,
        )
        .await;
    let run: crossagents_core::Run = response.json().await.unwrap();
    let work = t
        .hub
        .bus
        .store()
        .get_work(run.work_id.unwrap())
        .await
        .unwrap();
    assert_eq!(work.team_permission, Some(TeamPermission::Default));
    assert_eq!(
        t.get_json(&format!("/v1/agents/{}", lead.id)).await["config"]["permission"],
        "deny"
    );
    for member in [worker.id, reviewer.id] {
        assert!(
            t.get_json(&format!("/v1/agents/{member}")).await["config"]
                .get("permission")
                .is_none()
        );
    }
}
