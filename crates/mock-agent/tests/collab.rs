//! H1-1: identity, threads, retries, reminders, watches and the
//! notification digest, driven through the mock agent's `[call …]` directives.

mod common;

use common::TestHub;
use crossagents_core::{EventKind, MessageSource};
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

async fn group(t: &TestHub, lead: &crossagents_core::Agent, team: Vec<crossagents_core::AgentId>) {
    t.hub.bus.store().insert_work(&crossagents_core::Work {
        id: crossagents_core::WorkId::new(),
        title: "Collaboration".into(),
        repo: lead.home.clone(),
        lead: lead.id,
        team,
        team_permission: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        archived_at: None,
    }).await.unwrap();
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
    let response = t.post("/v1/works", serde_json::json!({
        "planner": lead,
        "request": "Inspect the executor contract.",
    })).await;
    assert_eq!(response.status(), 201, "{}", response.text().await.unwrap());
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
            |e| matches!(e.kind, EventKind::AgentTurnCompleted { id, .. } if id == lead),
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
                |e| matches!(e.kind, EventKind::AgentTurnCompleted { id, .. } if id == agent),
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
                |e| matches!(e.kind, EventKind::AgentTurnCompleted { id, .. } if id == agent),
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
        |e| matches!(e.kind, EventKind::AgentTurnCompleted { id, .. } if id == alice.id),
    )
    .await;
    t.send(alice.id, "[slow]").await;
    w.until(
        "alice busy",
        |e| matches!(e.kind, EventKind::AgentTurnStarted { id, .. } if id == alice.id),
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
    use crossagents_core::{AgentId, HumanAction, MessageId, PermissionDecision, driver::StopReason};

    // Race any approval against the completion of this very turn. An unexpected
    // answer from the policy is an assertion failure, not a timeout waiting for a question.
    async fn permission_turn(
        t: &TestHub,
        w: &mut common::Watcher,
        id: AgentId,
        prompt: &str,
        question: Option<(&str, &str)>,
        expected: &str,
    ) {
        let start = w.seen.len();
        let sent = t.send(id, prompt).await;
        let message: MessageId = serde_json::from_value(sent["message_id"].clone()).unwrap();
        let question_or_completion = |e: &crossagents_core::Event| {
            matches!(&e.kind, EventKind::HumanAsked { item } if item.from == id)
                || matches!(e.kind, EventKind::AgentTurnCompleted { id: agent, message_id, .. }
                    if agent == id && message_id == message)
        };
        let mut event = w.until(prompt, question_or_completion).await;
        if let Some((reason, title)) = question {
            let EventKind::HumanAsked { item } = event.kind else {
                panic!("{prompt}: completed without required human approval: {}", w.output());
            };
            assert_eq!(item.action, Some(HumanAction::Approval));
            assert!(item.text.contains(reason), "{}", item.text);
            assert!(item.text.contains(title), "{}", item.text);
            assert_eq!(item.options, vec!["允许".to_owned(), "拒绝".to_owned()]);
            assert_eq!(item.default.as_deref(), Some("拒绝"));
            t.post(
                &format!("/v1/questions/{}/answer", item.id),
                serde_json::json!({"answer":"拒绝"}),
            )
            .await
            .error_for_status()
            .unwrap();
            event = w.until("turn after human refusal", question_or_completion).await;
        }
        assert!(
            matches!(event.kind, EventKind::AgentTurnCompleted { stop_reason: StopReason::EndTurn, .. }),
            "{prompt}: expected turn completion, got {:?}", event.kind
        );
        let output: String = w.seen[start..]
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::AgentOutput { id: agent, text, .. } if *agent == id => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            output.contains(&format!("permission={expected} ")),
            "{prompt}: {output}"
        );
    }

    let t = TestHub::start().await;
    let lead = t.add_team_agent("permission-lead", Some("mock-haiku")).await;
    let first = t.add_team_agent("permission-first", Some("mock-haiku")).await;
    assert!(first.config.get("permission").is_none());
    let mut w = t.watch().await;
    let response = t.post("/v1/works", serde_json::json!({
        "planner": lead.id, "worker": first.id, "request": "Prepare the group.",
        "team_permission": "bypass"
    })).await;
    assert_eq!(response.status(), 201);
    let run: crossagents_core::Run = response.json().await.unwrap();
    let work_id = run.work_id.unwrap();
    assert_eq!(t.hub.bus.store().get_work(work_id).await.unwrap().team_permission,
        Some(crossagents_core::driver::TeamPermission::Bypass));
    assert_eq!(t.agent(first.id).await.config["permission"], "bypass");
    w.until("lead kickoff", |e| matches!(e.kind, EventKind::AgentTurnCompleted { id, .. } if id == lead.id)).await;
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
    assert!(t.hub.bus.store().get_run(run.id).await.unwrap().config.team.contains(&recruited.id));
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
async fn creating_work_with_explicit_default_ignores_staged_worker_overrides() {
    use crossagents_core::driver::TeamPermission;
    use serde_json::json;

    let t = TestHub::start().await;
    let lead = t.add_team_agent("default-lead", Some("mock-haiku")).await;
    let worker = t.add_team_agent("default-worker", Some("mock-haiku")).await;
    let reviewer = t.add_team_agent("default-reviewer", Some("mock-haiku")).await;
    for (id, permission) in [(lead.id, "deny"), (worker.id, "guard"), (reviewer.id, "deny")] {
        t.post(&format!("/v1/agents/{id}/settings"), json!({"permission":permission}))
            .await.error_for_status().unwrap();
    }
    let response = t.post("/v1/works", json!({
        "planner": lead.id, "worker": worker.id, "reviewer": reviewer.id,
        "request": "Prepare the group.", "team_permission": "default"
    })).await;
    assert_eq!(response.status(), 201);
    let run: crossagents_core::Run = response.json().await.unwrap();
    let work = t.hub.bus.store().get_work(run.work_id.unwrap()).await.unwrap();
    assert_eq!(work.team_permission, Some(TeamPermission::Default));
    assert_eq!(t.agent(lead.id).await.config["permission"], "deny");
    for member in [worker.id, reviewer.id] {
        assert!(t.agent(member).await.config.get("permission").is_none());
    }
}
