//! H1-1: identity, threads, retries, reminders, watches and the
//! notification digest, driven through the mock agent's `[call …]` directives.

mod common;

use common::{TestHub, call, git_repo, task_is};
use common::approval::permission_turn;
use common::work::{accept_verified as accept, assert_dispatch, complete_named_file as complete, task_by_key as task};
use crossagents_core::{AgentId, EventKind, MessageSource, Run, TaskStatus};
use serde_json::json;
use crossagents_core::tool_lifecycle::{ToolLifecycle, ToolOutcome};

fn input_of(event: &crossagents_core::Event) -> Option<(&str, &MessageSource)> {
    match &event.kind {
        EventKind::AgentInput {
            text,
            from: Some(from),
            ..
        } => Some((text.as_str(), from)),
        _ => None,
    }
}

async fn group(t: &TestHub, lead: &crossagents_core::Agent, team: Vec<AgentId>) {
    common::work::insert_group(t, "Collaboration", lead.home.clone(), lead.id, team).await;
}

#[tokio::test]
async fn whoami_lists_groups_and_tools() {
    let t = TestHub::start().await;
    let alice = t.add_team_agent("alice", None).await;
    group(&t, &alice, vec![]).await;
    let mut w = t.watch().await;
    t.send(alice.id, "[call whoami {}]").await;
    w.find("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    let out = w.output();
    // A plain chat outside any run: no role's group, no run tools.
    assert!(
        out.contains(r#""everyone""#) && !out.contains(r#""conversation""#),
        "{out}"
    );
    assert!(!out.contains(r#""assignee""#), "{out}");
    assert!(
        out.contains("remind_set") && !out.contains("work_start") && !out.contains("agent_spawn"),
        "{out}"
    );
    for run_tool in [
        "plan_submit",
        "task_complete",
        "task_create",
        "workspace_run",
    ] {
        assert!(!out.contains(run_tool), "{run_tool}: {out}");
    }
}

#[tokio::test]
async fn launched_agent_receives_the_hubs_executor_and_checkout_resources() {
    use crossagents_core::exec::{EXECUTABLE_ENV, RESOURCES_ENV};

    let repo = common::git_repo_with_files(&[
        (
            "crossagents.toml",
            "[resources]\nassets = { path = \"{checkout}/asset output\", access = \"shared\" }\n",
        ),
        ("src/README.md", ""),
        ("asset output/README.md", ""),
    ]);
    let (t, lead) = common::setup_lead(repo.path()).await;
    let mut watcher = t.watch().await;
    let response = t.post_expect("/v1/works", serde_json::json!({
        "planner": lead,
        "request": "Inspect the executor contract.",
    }), 201).await;
    let run: crossagents_core::Run = response.json().await.unwrap();
    assert!(run.works_in_checkout());
    assert_eq!(run.planner, lead);
    assert_eq!(
        t.hub.bus.store().team_work(lead).await.unwrap(),
        Some(run.work_id.unwrap())
    );
    let checkout = t.home.path()
        .join("worktrees")
        .join(run.branch.strip_prefix("crossagents/").unwrap())
        .join("integration");
    assert_eq!(
        std::fs::canonicalize(t.agent(lead).await.cwd).unwrap(),
        std::fs::canonicalize(&checkout).unwrap()
    );
    let assets = std::fs::canonicalize(checkout.join("asset output")).unwrap();
    watcher
        .until(
            "lead kickoff completed",
            common::agent_completed(lead),
        )
        .await;

    // A process launched from a subdirectory of the same managed checkout must also
    // resolve the resource relative to the checkout's root.
    let nested_cwd = checkout.join("src");
    let nested = t.add_agent_in("executor-contract", None, &nested_cwd).await;
    assert_eq!(
        std::fs::canonicalize(&nested.cwd).unwrap(),
        std::fs::canonicalize(&nested_cwd).unwrap()
    );
    for agent in [lead, nested.id] {
        let mut watcher = t.watch().await;
        t.send(agent, &format!("[env {EXECUTABLE_ENV}]")).await;
        watcher
            .until(
                "executor probe completed",
                common::agent_completed(agent),
            )
            .await;
        let out = watcher.output();
        let (_, program) = out
            .split_once(&format!("env {EXECUTABLE_ENV}="))
            .expect("the agent process reported its executor");
        let reported = std::fs::canonicalize(program.lines().next().unwrap()).unwrap();
        assert_eq!(reported, std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap());
        // TestHub mounts a different executable for MCP. It must not become the executor.
        assert_ne!(reported, std::fs::canonicalize(common::crossagents_bin()).unwrap());

        t.send(agent, &format!("[env {RESOURCES_ENV}]")).await;
        watcher
            .until(
                "resource probe completed",
                common::agent_completed(agent),
            )
            .await;
        let out = watcher.output();
        let (_, json) = out
            .split_once(&format!("env {RESOURCES_ENV}="))
            .expect("the agent process reported its resources");
        let json = json.lines().next().unwrap();
        let resources: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(resources.as_array().unwrap().len(), 1);
        assert_eq!(resources[0]["name"], "assets");
        assert_eq!(resources[0]["access"], "shared");
        let path = std::path::Path::new(resources[0]["path"].as_str().unwrap());
        assert!(path.is_absolute());
        // The Hub resolves the checkout, while the test home may use a Windows short
        // name or a symlink. Both paths must identify the actual asset directory.
        assert_eq!(std::fs::canonicalize(path).unwrap(), assets);
    }
}

#[tokio::test]
async fn replies_join_the_thread_and_retries_send_once() {
    let t = TestHub::start().await;
    let alice = t.add_team_agent("alice", None).await;
    let bob = t.add_team_agent("bob", None).await;
    group(&t, &alice, vec![bob.id]).await;
    let mut w = t.watch().await;

    t.send(
        alice.id,
        &format!(r#"[call agent_send {{"to":"{}","text":"ping, are you there?"}}]"#, bob.id),
    )
    .await;
    let ping = w
        .until("bob gets ping", |e| {
            e.kind.agent_id() == Some(bob.id)
                && input_of(e).is_some_and(|(text, _)| text.contains("ping"))
        })
        .await;
    let EventKind::AgentInput {
        message_id: ping_id,
        from,
        thread,
        ..
    } = ping.kind
    else {
        unreachable!()
    };
    assert_eq!(from, Some(MessageSource::Agent { agent_id: alice.id }));
    assert_eq!(thread, None);

    // A retried send within the minute is the same message.
    w.find("alice done", |e| {
        e.kind.agent_id() == Some(alice.id)
            && matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    t.send(
        alice.id,
        &format!(r#"[call agent_send {{"to":"{}","text":"ping, are you there?"}}]"#, bob.id),
    )
    .await;
    w.until("alice done again", |e| {
        e.kind.agent_id() == Some(alice.id)
            && matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    assert!(w.output().contains(r#""repeated": true"#), "{}", w.output());

    // Bob answers; Alice's input joins the thread and quotes what it answers.
    let reply = format!(
        r#"[call agent_send {{"to":"{}","text":"pong","reply_to":"{ping_id}"}}]"#,
        alice.id
    );
    t.send(bob.id, &reply).await;
    let pong = w
        .until("alice gets pong", |e| {
            e.kind.agent_id() == Some(alice.id)
                && input_of(e).is_some_and(|(text, _)| text.contains("pong"))
        })
        .await;
    let EventKind::AgentInput {
        reply_to,
        thread,
        reply_excerpt,
        ..
    } = pong.kind
    else {
        unreachable!()
    };
    assert_eq!(reply_to, Some(ping_id));
    assert_eq!(thread, Some(ping_id));
    assert_eq!(reply_excerpt.as_deref(), Some("ping, are you there?"));
    let pings = w
        .seen
        .iter()
        .filter(|e| {
            e.kind.agent_id() == Some(bob.id)
                && input_of(e).is_some_and(|(t, _)| t.contains("ping"))
        })
        .count();
    assert_eq!(pings, 1, "the retried ping was delivered again");
}

#[tokio::test]
async fn reminders_and_watches_arrive_as_one_digest() {
    let t = TestHub::start().await;
    let alice = t.add_team_agent("alice", None).await;
    let bob = t.add_team_agent("bob", None).await;
    group(&t, &alice, vec![bob.id]).await;
    let mut w = t.watch().await;

    // A reminder comes due and arrives as a notice.
    t.send(
        alice.id,
        &format!(
            r#"[call remind_set {{"after_minutes":0.02,"note":"check the build"}}] [call watch {{"agent":"{}","on":["done"]}}]"#,
            bob.id
        ),
    )
    .await;
    w.find("reminder fired", |e| {
        matches!(e.kind, EventKind::ReminderFired { .. })
    })
    .await;
    w.find("notice to alice", |e| {
        e.kind.agent_id() == Some(alice.id)
            && input_of(e).is_some_and(|(text, from)| {
                *from == MessageSource::Notice && text.contains("check the build")
            })
    })
    .await;

    // While Alice is busy, news about Bob gathers in one waiting digest.
    w.until(
        "alice read the notice",
        common::agent_completed(alice.id),
    )
    .await;
    t.send(alice.id, "[slow]").await;
    w.until(
        "alice busy",
        common::agent_started(alice.id),
    )
    .await;
    t.send(bob.id, "one").await;
    w.until("first notice queued", |e| {
        e.kind.agent_id() == Some(alice.id)
            && input_of(e).is_some_and(|(text, from)| {
                *from == MessageSource::Notice && text.contains("bob finished a turn")
            })
    })
    .await;
    t.send(bob.id, "two").await;
    w.until(
        "digest updated",
        |e| matches!(e.kind, EventKind::AgentInputUpdated { id, .. } if id == alice.id),
    )
    .await;
    let queued_notices = w
        .seen
        .iter()
        .filter(|e| {
            e.kind.agent_id() == Some(alice.id)
                && input_of(e).is_some_and(|(text, from)| {
                    *from == MessageSource::Notice && text.contains("bob")
                })
        })
        .count();
    assert_eq!(queued_notices, 1, "notices piled up instead of merging");
    t.post(&format!("/v1/agents/{}/cancel", alice.id), serde_json::json!({}))
        .await;
}

/// The text of `event` when it is a message for `to` that the hub forwarded from `from`.
fn forwarded_to(
    event: &crossagents_core::Event,
    to: crossagents_core::AgentId,
    from: crossagents_core::AgentId,
) -> bool {
    event.kind.agent_id() == Some(to)
        && input_of(event).is_some_and(|(text, source)| {
            text.contains("forwarded by the hub")
                && *source == MessageSource::Agent { agent_id: from }
        })
}

#[tokio::test]
async fn an_answer_only_written_reaches_the_teammate_who_asked() {
    let t = TestHub::start().await;
    let alice = t.add_team_agent("alice", None).await;
    let bob = t.add_team_agent("bob", None).await;
    group(&t, &alice, vec![bob.id]).await;
    let mut w = t.watch().await;

    // Bob (the mock) answers in text only: its echo of the question.
    t.send(
        alice.id,
        &format!(r#"[call agent_send {{"to":"{}","text":"what did the tests say?"}}]"#, bob.id),
    )
    .await;
    let ask = w
        .until("bob gets the question", |e| {
            e.kind.agent_id() == Some(bob.id)
                && input_of(e).is_some_and(|(text, _)| text.contains("what did the tests say?"))
        })
        .await;
    let EventKind::AgentInput {
        message_id: ask_id,
        text,
        ..
    } = ask.kind
    else {
        unreachable!()
    };
    // The header names the message, so it can be answered with reply_to alone.
    assert!(
        text.starts_with(&format!("Message from alice (id {ask_id}):")),
        "{text}"
    );

    let answer = w
        .until("alice gets bob's answer", |e| {
            forwarded_to(e, alice.id, bob.id)
        })
        .await;
    let EventKind::AgentInput {
        message_id: answer_id,
        text,
        reply_to,
        ..
    } = answer.kind
    else {
        unreachable!()
    };
    assert_eq!(reply_to, Some(ask_id));
    assert!(
        text.contains("what did the tests say?"),
        "the answer is bob's turn text: {text}"
    );

    // Alice's own text answer to the forwarded one stays with her: nothing bounces back.
    w.until("alice answered the forward", |e| {
        matches!(&e.kind, EventKind::AgentTurnCompleted { id, message_id, .. } if *id == alice.id && *message_id == answer_id)
    })
    .await;
    // A forward would be on its way by now; a person's message to bob goes in after it.
    let sent = t.send(bob.id, "a person's message").await;
    let settled: crossagents_core::MessageId =
        serde_json::from_value(sent["message_id"].clone()).unwrap();
    w.until("bob takes the person's message", |e| {
        matches!(&e.kind, EventKind::AgentTurnCompleted { id, message_id, .. } if *id == bob.id && *message_id == settled)
    })
    .await;
    let to_bob = w
        .seen
        .iter()
        .filter(|e| forwarded_to(e, bob.id, alice.id))
        .count();
    assert_eq!(
        to_bob, 0,
        "an answer to a forwarded answer was forwarded again"
    );
    // Nor is a person's message answered back to anyone.
    let to_alice = w
        .seen
        .iter()
        .filter(|e| forwarded_to(e, alice.id, bob.id))
        .count();
    assert_eq!(to_alice, 1, "{to_alice} forwards to alice");
}

#[tokio::test]
async fn recruited_worker_obeys_the_work_permission_at_turn_boundaries() {
    use crossagents_core::{MessageId, PermissionDecision, StopReason};

    let t = TestHub::start().await;
    let lead = t.add_team_agent("permission-lead", Some("mock-haiku")).await;
    let first = t.add_team_agent("permission-first", Some("mock-haiku")).await;
    assert!(first.config.get("permission").is_none());
    let mut w = t.watch().await;
    let response = t.post_expect("/v1/works", serde_json::json!({
        "planner": lead.id, "worker": first.id, "request": "Prepare the group.",
        "team_permission": "bypass"
    }), 201).await;
    let run: crossagents_core::Run = response.json().await.unwrap();
    let work_id = run.work_id.unwrap();
    assert_eq!(t.hub.bus.store().get_work(work_id).await.unwrap().team_permission,
        Some(crossagents_core::driver::TeamPermission::Bypass));
    assert_eq!(t.agent(first.id).await.config["permission"], "bypass");
    w.until("lead kickoff", common::agent_completed(lead.id)).await;
    let sent = t.send(lead.id, &common::call("agent_spawn", serde_json::json!({"name":"permission-recruit"}))).await;
    let recruit_turn: MessageId = serde_json::from_value(sent["message_id"].clone()).unwrap();
    let result = w
        .until("recruit tool result", |e| {
            matches!(&e.kind,
        EventKind::AgentMcpExecution { key, tool, lifecycle: ToolLifecycle::Terminal { .. } } if key.request.agent_id == lead.id && tool == "agent_spawn")
        })
        .await;
    assert!(matches!(
        result.kind,
        EventKind::AgentMcpExecution { lifecycle: ToolLifecycle::Terminal { outcome: ToolOutcome::Succeeded { .. } }, .. }
    ));
    // AgentCreated provides the HTTP identity, but precedes the durable team join.
    // A successful agent_spawn is recorded only after both the agent and membership are stored.
    let recruited_run = serde_json::json!(run.id);
    let recruited_id = w
        .seen
        .iter()
        .find_map(|e| match &e.kind {
            EventKind::AgentCreated { agent }
                if agent.config["spawned_by_run"] == recruited_run =>
            {
                Some(agent.id)
            }
            _ => None,
        })
        .expect("successful recruit published its agent identity");
    w.until("lead received the recruit result", |e| {
        matches!(e.kind,
        EventKind::AgentTurnCompleted { id, message_id, stop_reason: StopReason::EndTurn }
            if id == lead.id && message_id == recruit_turn)
    })
    .await;
    let recruited = t.agent(recruited_id).await;
    assert_eq!(recruited.name, "permission-recruit");
    assert_eq!(recruited.config["permission"], "bypass");
    assert_eq!(t.agent(first.id).await.config["permission"], "bypass");
    assert!(t.hub.bus.store().get_work(work_id).await.unwrap().team.contains(&recruited.id));
    assert_eq!(t.hub.bus.store().team_work(recruited.id).await.unwrap(), Some(work_id));
    assert!(t.run(run.id).await.config.team.contains(&recruited.id));
    // Establish that the original live process actually bypasses the dangerous request.
    permission_turn(&t, &mut w, recruited.id, "[tool]", None, "yes").await;
    // Change the live worker's choice before its next turn. The old process must not
    // keep bypassing the newly selected guard.
    let response = t.client.put(format!("{}/v1/works/{work_id}/team-permission", t.base))
        .bearer_auth(&t.hub.token).json(&serde_json::json!({"permission":"guard"}))
        .send().await.unwrap();
    assert_eq!(response.status(), 200);
    // The subprocess only sends ACP messages. Guard asks for dangerous changes and
    // opaque execution, but permits ordinary reads and unclassified ID-only requests.
    for (prompt, expected_kind, title, reason) in [
        (
            "[tool]", "edit", "Edit .github/workflows/ci.yml",
            Some("changes CI configuration"),
        ),
        (
            "[tool-execute]", "execute", "git status",
            Some("cannot verify command details"),
        ),
        ("[tool-read]", "read", "Read src/main.rs", None),
        ("[tool-unknown]", "tool", "tool", None),
    ] {
        let start = w.seen.len();
        let (decision, expected) = if reason.is_some() {
            (PermissionDecision::Deny, "no")
        } else {
            (PermissionDecision::Allow, "yes")
        };
        permission_turn(
            &t, &mut w, recruited.id, prompt, reason.map(|why| (why, title)), expected,
        ).await;
        assert!(w.seen[start..].iter().any(|e| matches!(&e.kind,
            EventKind::AgentApprovalResolved { id, kind, title: actual, resolution, .. }
                if *id == recruited.id && kind == expected_kind && actual == title &&
                    matches!(resolution, crossagents_core::tool_lifecycle::ApprovalResolution::Allowed { .. })
                        == (decision == PermissionDecision::Allow))),
            "{prompt}: expected guard decision {decision:?} for {expected_kind} {title}");
    }
    // The existing process was guarded. The next turn must use the stricter shared choice.
    let response = t.client.put(format!("{}/v1/works/{work_id}/team-permission", t.base))
        .bearer_auth(&t.hub.token).json(&serde_json::json!({"permission":"deny"}))
        .send().await.unwrap();
    assert_eq!(response.status(), 200);
    for prompt in ["[tool]", "[tool-execute]", "[tool-read]", "[tool-unknown]"] {
        permission_turn(&t, &mut w, recruited.id, prompt, None, "no").await;
    }
}

#[tokio::test]
async fn removed_workers_finish_existing_claims_but_get_no_new_assignment() {
    let repo = git_repo();
    let (t, lead, removed) = common::setup_team(repo.path()).await;
    let current = t.add_team_agent_in("backup", None, repo.path()).await;
    let other_lead = t.add_team_agent_in("other-lead", None, repo.path()).await;
    let duplicate = t.post_json_expect("/v1/team-agents", json!({
        "name":"coder", "plugin":"mock", "cwd":repo.path()
    }), 409).await;
    assert_eq!(duplicate["error"]["code"], "conflict");
    assert_eq!(duplicate["error"]["message"], "conflict: agent name \"coder\" is already taken");
    let agents = t.get_json("/v1/agents").await;
    let coders: Vec<_> = agents["agents"].as_array().unwrap().iter()
        .filter(|agent| agent["name"] == "coder")
        .map(|agent| agent["id"].clone())
        .collect();
    assert_eq!(coders, [json!(removed)]);
    let outside = t.add_team_agent_in("outside-coder", None, repo.path()).await;
    let other = common::work::insert_group(&t, "Other team", repo.path().to_path_buf(), other_lead.id, vec![outside.id]).await;

    let ask = call("task_ask", json!({"task_id": "{task_id}", "question": "Ready to proceed?"}));
    let plan = call("plan_submit", json!({"tasks": [
        {"key":"a", "title":"a", "assignee":"coder", "spec":{
            "goal":ask, "scope":{"allow":["a.txt"]}, "acceptance":["git grep -q done -- a.txt"]
        }},
        {"key":"b", "title":"b", "assignee":"coder", "depends_on":["a"], "spec":{
            "goal":complete("b"), "scope":{"allow":["b.txt"]}, "acceptance":["git grep -q done -- b.txt"]
        }},
        {"key":"c", "title":"c", "depends_on":["a"], "spec":{
            "goal":complete("c"), "scope":{"allow":["c.txt"]}, "acceptance":["git grep -q done -- c.txt"]
        }}
    ]}));
    let mut watch = t.watch().await;
    let run: Run = t.post("/v1/works", json!({
        "request": plan, "planner": lead, "worker": removed, "team": [current.id],
        "auto_approve": true
    })).await.error_for_status().unwrap().json().await.unwrap();
    watch.until("first worker waiting for its answer", task_is("a", TaskStatus::WaitingAnswer)).await;
    let a = task(&t, &run, "a").await;
    let b = task(&t, &run, "b").await;
    let c = task(&t, &run, "c").await;
    assert_eq!(a.assignee, Some(removed));
    assert_eq!((b.status, b.worker_template), (TaskStatus::Pending, Some(removed)));
    assert_eq!((c.status, c.worker_template), (TaskStatus::Pending, None));
    assert_dispatch(&t, &run, "a", removed).await;
    let initial_claim = t.hub.bus.store().claim_of(removed).await.unwrap().unwrap();

    let work_id = run.work_id.unwrap();
    t.client.put(format!("{}/v1/works/{work_id}/team", t.base))
        .bearer_auth(&t.hub.token)
        .json(&json!({"members": [current.id], "worker": current.id}))
        .send().await.unwrap().error_for_status().unwrap();
    watch.find("explicit pending assignment waits for reassignment", |event| matches!(&event.kind,
        EventKind::NoticeRecorded { id, line, .. }
            if *id == lead && line.contains("#b") && line.contains("task_assign")
    )).await;
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));

    // A real Hub restart retains the admission of the existing task. Its issuer can
    // answer the question and the removed worker's original segment can finish.
    drop(watch);
    let t = t.restart().await;
    let mut watch = t.watch().await;
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));
    // The old segment answers and writes, but ends twice without reporting and stalls.
    t.send(lead, &call("task_answer", json!({"task":"a", "answer":"[write a.txt=done]"}))).await;
    watch.find("removed worker stalls while still holding its claim", task_is("a", TaskStatus::Stalled)).await;
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));
    let boss = t.agent(lead).await;
    let refused = t.execute_tool(&boss, "task_assign", json!({
        "task":"a", "to": removed, "fresh": true
    })).await.unwrap_err();
    assert!(refused.to_string().contains("not on this run's team"), "{refused}");
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));
    // An unrelated team's session cannot use the stalled task's narrow resume exception.
    for address in [outside.name.clone(), outside.id.to_string()] {
        let refused = t.execute_tool(&boss, "task_assign", json!({
            "task":"a", "to":address, "fresh": false
        })).await.unwrap_err();
        assert!(refused.to_string().contains("not on this run's team"), "{refused}");
    }
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));
    assert_eq!(t.hub.bus.store().team_work(outside.id).await.unwrap(), Some(other.id));
    assert!(t.hub.bus.store().claim_of(outside.id).await.unwrap().is_none());

    // The issuer resumes that exact claim instead of starting a new segment.
    t.send(lead, &call("task_assign", json!({
        "task":"a", "to":"coder", "fresh": false, "reason": complete("a")
    }))).await;
    watch.find("resumed worker reports", task_is("a", TaskStatus::Passed)).await;
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim));
    assert_dispatch(&t, &run, "a", removed).await;
    common::lead_accepts_when_waiting(&t, &mut watch, lead, "a", &accept("a")).await;
    watch.find("automatic task passes", task_is("c", TaskStatus::Passed)).await;
    assert_dispatch(&t, &run, "c", current.id).await;
    common::lead_accepts_when_waiting(&t, &mut watch, lead, "c", &accept("c")).await;
    watch.find("automatic task merged", task_is("c", TaskStatus::Merged)).await;

    let waiting = task(&t, &run, "b").await;
    assert_eq!((waiting.status, waiting.assignee, waiting.worker_template),
        (TaskStatus::Pending, None, Some(removed)));
    assert!(waiting.progress.as_deref().is_some_and(|line| line.contains("task_assign")));
    assert!(waiting.handoffs.is_empty());
    assert!(t.hub.bus.store().claim_of(removed).await.unwrap().is_none());
    assert!(t.hub.bus.store().claim_of(outside.id).await.unwrap().is_none());
    // Neither the removed worker nor an outside agent may be assigned a new task.
    for who in [removed, outside.id] {
        let refused = t.execute_tool(&boss, "task_assign", json!({
            "task":"b", "to":who, "fresh": false
        })).await.unwrap_err();
        assert!(refused.to_string().contains("not on this run's team"), "{refused}");
    }
    let still_waiting = task(&t, &run, "b").await;
    assert_eq!((still_waiting.status, still_waiting.assignee, still_waiting.worker_template),
        (TaskStatus::Pending, None, Some(removed)));
    assert!(still_waiting.handoffs.is_empty());

    t.send(lead, &call("task_assign", json!({"task":"b", "to":"backup"}))).await;
    watch.find("reassigned task passes", task_is("b", TaskStatus::Passed)).await;
    assert_dispatch(&t, &run, "b", current.id).await;
    common::lead_accepts_when_waiting(&t, &mut watch, lead, "b", &accept("b")).await;
    watch.find("reassigned task merged", task_is("b", TaskStatus::Merged)).await;
    for key in ["a", "b", "c"] {
        let output = std::process::Command::new("git")
            .current_dir(repo.path()).args(["show", &format!("{}:{key}.txt", run.branch)])
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "done");
    }
}
