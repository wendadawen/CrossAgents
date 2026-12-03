//! A work's rounds have one order: the store, not the `run.created` snapshot.
//!
//! Creating a run publishes `run.created` before the run is placed in its work, so that
//! event's `work_id` stays null. `run_next` then adds the next round to the work. The
//! transcript, including a later page and a hub that folded the log again from scratch,
//! numbers both rounds from the store. Deleting a round keeps its place, so the one after
//! it does not reuse the number.

use crossagents_core::{EventKind, LeadPlace, RunConfig, RunPolicy};
use crossagents_orchestrator::NewRun;
use crossagents_hub::{HubConfig, RunningHub};
use reqwest::Client;
use serde_json::{Value, json};

use super::TestHub;

struct Hub {
    hub: RunningHub,
    client: Client,
    token: String,
    base: String,
}

impl Hub {
    fn from_parts(hub: RunningHub, client: Client) -> Self {
        let token = hub.token.clone();
        let base = format!("http://{}", hub.addr);
        Self {
            hub,
            client,
            token,
            base,
        }
    }

    async fn get(&self, path: &str) -> Value {
        let resp = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "{path} -> {status} {text}");
        serde_json::from_str(&text).unwrap()
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>, bearer: &str) -> Value {
        let url = format!("{}{path}", self.base);
        let call = match method {
            "POST" => self.client.post(url),
            "DELETE" => self.client.delete(url),
            _ => panic!("unsupported {method}"),
        };
        let call = call.bearer_auth(bearer);
        let resp = match body {
            Some(body) => call.json(&body).send().await.unwrap(),
            None => call.send().await.unwrap(),
        };
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "{method} {path} -> {status} {text}");
        if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap()
        }
    }
}

fn round_started(body: &Value) -> Vec<(String, u64, Option<String>, u64)> {
    body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["kind"] == "round_started")
        .map(|entry| {
            (
                entry["run_id"].as_str().unwrap().to_owned(),
                entry["round"].as_u64().unwrap(),
                entry["work_id"].as_str().map(str::to_owned),
                entry["seq"].as_u64().unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn work_rounds_follow_the_group_not_the_creation_event() {
    let t = TestHub::start().await;
    let created = t.create("lead").await;
    let status = created.status();
    let body = created.text().await.unwrap();
    assert!(status.is_success(), "{body}");
    let agent: crossagents_core::Agent = serde_json::from_str(&body).unwrap();

    let live = Hub::from_parts(t.hub, t.client);
    // Kept until the restarted hub has stopped: it is the database directory.
    let _home = t._home;
    let paths = t.paths;

    // Create an initially ungrouped run through the real orchestrator and persistent store,
    // then exercise the public run_next protocol that actually assigns its work_id.
    let first = live.hub.orchestrator.create_run_with_choice(NewRun {
        origin_chat_id: None,
        request: "第一轮".into(),
        title: Some("第一轮".into()),
        planner: agent.id,
        config: RunConfig {
            worker: agent.id,
            reviewer: None,
            auto_approve: false,
            max_attempts: RunConfig::DEFAULT_MAX_ATTEMPTS,
            team: vec![],
            policy: RunPolicy::default(),
        },
        repo: None,
        base_branch: None,
        lead_place: LeadPlace::InPlace,
        attachments: vec![],
    }, None, false).await.unwrap();
    assert_eq!(first.work_id, None);
    let first_id = first.id.to_string();

    let store = live.hub.bus.store().clone();
    let created_work = store
        .events_since(0, 5_000)
        .await
        .unwrap()
        .into_iter()
        .find_map(|event| match event.kind {
            EventKind::RunCreated { run } if run.id.to_string() == first_id => Some(run.work_id),
            _ => None,
        });
    assert_eq!(
        created_work,
        Some(None),
        "the creation event keeps the null work id from before the run joined the work"
    );

    live.send(
        "POST",
        &format!("/v1/runs/{first_id}/cancel"),
        Some(json!({})),
        &live.token,
    )
    .await;
    let before_group = live.get(&format!("/v1/agents/{}/transcript", agent.id)).await;
    assert_eq!(round_started(&before_group)[0].2, None);

    let session = live.hub.issue_agent_token(agent.id).await;
    let second = live
        .send(
            "POST",
            "/v1/me/tools/run_next",
            Some(json!({ "title": "第二轮", "request": "接着做" })),
            &session,
        )
        .await;
    let second_id = second["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("run_next did not start a round: {second}"))
        .to_owned();
    let work_id = second["work_id"].as_str().unwrap().to_owned();
    assert_eq!(live.get(&format!("/v1/runs/{first_id}")).await["run"]["work_id"], work_id);

    let transcript = live
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await;
    let rounds = round_started(&transcript);
    assert_eq!(
        rounds
            .iter()
            .map(|(id, n, work, _)| (id.as_str(), *n, work.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            (first_id.as_str(), 1, Some(work_id.as_str())),
            (second_id.as_str(), 2, Some(work_id.as_str())),
        ],
        "transcript rounds: {rounds:?}"
    );
    let ended = transcript["entries"].as_array().unwrap().iter()
        .find(|entry| entry["kind"] == "round_ended" && entry["run_id"] == first_id)
        .expect("first round ended");
    assert_eq!(ended["round"], 1);
    assert_eq!(ended["work_id"], work_id);
    let second_seq = rounds[1].3;
    let page = live
        .get(&format!(
            "/v1/agents/{}/transcript?limit=1&before={}",
            agent.id,
            second_seq + 1
        ))
        .await;
    let paged = round_started(&page);
    assert_eq!(paged.len(), 1, "page: {page}");
    assert_eq!(paged[0].0, second_id);
    assert_eq!(paged[0].1, 2, "a page must not renumber the round it holds");
    assert_eq!(paged[0].2.as_deref(), Some(work_id.as_str()));

    // Fold again from the log, as a restarted hub does. The files stay; the process does not.
    let token = live.token.clone();
    let client = live.client.clone();
    live.hub.shutdown();
    live.hub.wait().await.unwrap();
    let hub = crossagents_hub::start(HubConfig::new(paths, 0))
        .await
        .unwrap();
    let live = Hub {
        base: format!("http://{}", hub.addr),
        token,
        client,
        hub,
    };
    let again = live
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await;
    assert_eq!(
        round_started(&again)
            .iter()
            .map(|(id, n, work, _)| (id.as_str(), *n, work.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            (first_id.as_str(), 1, Some(work_id.as_str())),
            (second_id.as_str(), 2, Some(work_id.as_str())),
        ]
    );

    live.send(
        "POST",
        &format!("/v1/runs/{second_id}/cancel"),
        Some(json!({})),
        &live.token,
    )
    .await;
    live.send(
        "DELETE",
        &format!("/v1/runs/{second_id}"),
        None,
        &live.token,
    )
    .await;
    let after_delete = live
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await;
    let kept = round_started(&after_delete);
    assert_eq!(kept[0].1, 1);
    assert_eq!(
        kept[1].1, 2,
        "deleting a round does not renumber the one that remains in the log"
    );

    let session = live.hub.issue_agent_token(agent.id).await;
    let third = live
        .send(
            "POST",
            "/v1/me/tools/run_next",
            Some(json!({ "title": "第三轮", "request": "再来一轮" })),
            &session,
        )
        .await;
    let third_id = third["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("run_next after delete: {third}"))
        .to_owned();
    let transcript = live
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await;
    assert_eq!(
        round_started(&transcript)
            .iter()
            .map(|(id, n, work, _)| (id.as_str(), *n, work.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            (first_id.as_str(), 1, Some(work_id.as_str())),
            (second_id.as_str(), 2, Some(work_id.as_str())),
            (third_id.as_str(), 3, Some(work_id.as_str())),
        ]
    );

    assert_eq!(live.get(&format!("/v1/runs/{third_id}")).await["round"], 3);
    assert_eq!(live.get(&format!("/v1/runs/{first_id}")).await["round"], 1);

    let detail = live.get(&format!("/v1/works/{work_id}")).await;
    let places: Vec<(String, u64, bool)> = detail["rounds"]
        .as_array()
        .unwrap_or_else(|| panic!("work detail has no round order: {detail}"))
        .iter()
        .map(|place| {
            (
                place["run_id"].as_str().unwrap().to_owned(),
                place["round"].as_u64().unwrap(),
                place["deleted"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        places,
        vec![
            (first_id.clone(), 1, false),
            (second_id.clone(), 2, true),
            (third_id.clone(), 3, false),
        ]
    );
    let live_ids: Vec<&str> = detail["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["id"].as_str().unwrap())
        .collect();
    assert_eq!(live_ids, vec![first_id.as_str(), third_id.as_str()]);
}
