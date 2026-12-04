//! The guarded permission callback is exercised over the actual Codex JSON-RPC
//! fixture, with Hub HTTP/SSE and the durable SQLite receipt.
mod common;

use common::TestHub;
use common::approval::{answer, ask_marker, asked, is_open, marker_exists, receipt, session, start};
use crossagents_api_types::EventKind;
use crossagents_core::tool_lifecycle::{
    ApprovalCancellationReason, ApprovalDenialReason, ApprovalGrantReason, ApprovalResolution,
    ApprovalScope, DeliveryEvidence, ToolLifecycle, ToolOutcome,
};
use crossagents_core::{
    Agent, HumanAction, HumanItem, HumanItemStatus, MessageId, PermissionDecision, Store,
};
use serde_json::{Value, json};

#[tokio::test]
async fn real_solo_approval_admission_requires_a_managed_account() {
    let t = start().await;
    // The native harness normally seeds this account implicitly. The standalone
    // CLI Hub starts with account detection disabled, so exercise that boundary.
    assert_eq!(t.delete("/v1/accounts/test-codex").await.status(), 204);
    let unbound = common::approval::guarded(&t, json!({})).await;
    let mut w = t.watch().await;
    t.send(unbound.id, "[tool-marker]").await;
    let failure = w
        .until("unbound Codex startup refused", |event| {
            matches!(&event.kind, EventKind::AgentError { id, .. } if *id == unbound.id)
        })
        .await;
    let EventKind::AgentError { message, .. } = failure.kind else {
        unreachable!()
    };
    assert!(message.contains("Codex 账号"), "{message}");
    assert!(
        t.get_json("/v1/questions").await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        t.hub.bus.store().pending_approvals().await.unwrap().is_empty()
    );
    assert!(!marker_exists(&t));

    // The browser fixture uses the actual account and agent creation endpoints.
    let account = t
        .post_json_expect(
            "/v1/accounts",
            json!({"id": "approval-fixture", "provider": "codex"}),
            201,
        )
        .await;
    let agent: Agent = t
        .post_expect(
            "/v1/agents",
            json!({
                "name": "guarded-with-account", "topic": "Approval with account",
                "plugin": "codex", "model": "mock-codex", "cwd": t.home.path(),
                "config": { "account": account["id"], "permission": "guard",
                    "policy": { "human_ask": "timeout", "ask_timeout_minutes": 3 } }
            }),
            201,
        )
        .await
        .json()
        .await
        .unwrap();
    let sent = t.send(agent.id, "[tool-marker]").await;
    let message_id: MessageId = serde_json::from_value(sent["message_id"].clone()).unwrap();
    let asked = w.until("first real approval with explicit account", |event| {
        matches!(&event.kind, EventKind::HumanAsked { item } if item.from == agent.id)
            || matches!(&event.kind, EventKind::AgentError { id, .. } if *id == agent.id)
            || matches!(&event.kind, EventKind::AgentTurnCompleted { id, message_id: id_of_turn, .. }
                if *id == agent.id && *id_of_turn == message_id)
    }).await;
    let item = match asked.kind {
        EventKind::HumanAsked { item } => item,
        kind => panic!("expected native approval, observed {kind:?}; output: {}", w.output()),
    };
    assert_eq!(item.action, Some(HumanAction::Approval));
    let open = t.get_json("/v1/questions").await;
    assert_eq!(open["items"], json!([&item]));
    let record = receipt(&t, &item.id).await;
    assert_eq!(record.receipt.key().agent_id, agent.id);
    assert_eq!(record.receipt.resolution(), None);
    assert_eq!(record.receipt.delivery(), None);
    assert!(
        record.vendor_request.as_ref().is_some_and(|(_, turn)| turn.is_some())
    );
    assert!(!marker_exists(&t));

    assert_eq!(answer(&t, &item, "拒绝").await.status(), 200);
    w.find("turn finished after denial", |event| {
        matches!(&event.kind, EventKind::AgentTurnCompleted { id, message_id: turn, .. }
            if *id == agent.id && *turn == message_id)
    }).await;
    let delivered = w.find("exact approval response written", |event| {
        matches!(&event.kind, EventKind::AgentApprovalDelivered { key, delivery, link: Some(link), .. }
            if key == record.receipt.key() && delivery.action == PermissionDecision::Deny
                && delivery.evidence == DeliveryEvidence::Written && link.call().message_id == message_id)
    }).await;
    let EventKind::AgentApprovalDelivered { key, link: Some(link), .. } = delivered.kind else {
        unreachable!()
    };
    assert_eq!(
        link.related(),
        &crossagents_core::tool_lifecycle::RelatedRequest::Approval(key)
    );
    assert_eq!(
        receipt(&t, &item.id).await.receipt.resolution(),
        Some(ApprovalResolution::Denied {
            reason: ApprovalDenialReason::Human,
        })
    );
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    assert!(!marker_exists(&t));
}

#[tokio::test]
async fn real_deadline_expires_without_a_sweep_and_late_allow_never_executes() {
    let (t, agent, mut w, item) = asked(json!({"human_ask": "timeout", "ask_timeout_minutes": 0.02})).await;
    let delay = (item.timeout_at.unwrap() - chrono::Utc::now())
        .to_std()
        .unwrap_or_default();
    tokio::time::sleep(delay + std::time::Duration::from_millis(10)).await;
    // The API checks the deadline itself, regardless of whether the timed
    // settlement has reached the card before this concurrent late request.
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);

    let terminal = w
        .until("approval deadline", |event| {
            matches!(&event.kind, EventKind::HumanAnswered { item: decided }
            if decided.id == item.id && decided.status == HumanItemStatus::Defaulted)
        })
        .await;
    let EventKind::HumanAnswered { item: expired } = terminal.kind else {
        unreachable!()
    };
    let elapsed = expired.answered_at.unwrap() - item.timeout_at.unwrap();
    assert!(elapsed >= chrono::Duration::zero());
    // The old 30-second watch tick cannot satisfy this.
    assert!(elapsed < chrono::Duration::seconds(10), "{elapsed}");
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    w.find("turn finished after expiry", common::turn_completed)
        .await;
    let store = t.hub.bus.store();
    let record = receipt(&t, &item.id).await;
    assert_eq!(
        record.receipt.resolution(),
        Some(ApprovalResolution::Denied {
            reason: ApprovalDenialReason::Expired,
        })
    );
    let key = record.receipt.key();
    let delivered = w
        .find("vendor response written", |event| {
            matches!(&event.kind, EventKind::AgentApprovalDelivered { key: observed, delivery, .. }
            if observed == key && delivery.action == PermissionDecision::Deny
                && delivery.evidence == DeliveryEvidence::Written)
        })
        .await;
    assert!(matches!(
        delivered.kind,
        EventKind::AgentApprovalDelivered { link: Some(_), .. }
    ));
    let saved = store.get_approval(key).await.unwrap().unwrap();
    assert_eq!(
        saved.receipt.delivery().unwrap().evidence,
        DeliveryEvidence::Written
    );
    let transcript: crossagents_api_types::Transcript = t
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await
        .json()
        .await
        .unwrap();
    assert!(transcript.entries.iter().any(|entry| matches!(entry,
        crossagents_api_types::TimelineEntry::Approval { receipt, link: Some(_), .. }
            if receipt == &saved.receipt)));
    // The terminal tool observation comes from the fixture's explicit declined item.
    // A written response alone does not establish this outcome.
    assert!(
        transcript
            .turns()
            .flat_map(|turn| &turn.items)
            .any(|entry| matches!(
                entry,
                crossagents_api_types::TranscriptItem::ToolCall {
                    lifecycle: ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Refused { .. }
                    },
                    ..
                }
            ))
    );
    assert_eq!(store.get_human_item(&item.id).await.unwrap(), expired);
    assert!(!marker_exists(&t));
    assert!(!is_open(&t, &item.id).await);
}

#[tokio::test]
async fn competing_answers_have_one_winner_and_only_allow_executes() {
    let (t, agent, mut w, item) = asked(json!({"human_ask": "allow"})).await;
    let id = &item.id;
    assert!(is_open(&t, id).await);

    let (allowed, denied) = tokio::join!(answer(&t, &item, "允许"), answer(&t, &item, "拒绝"));
    assert!(matches!(
        (allowed.status().as_u16(), denied.status().as_u16()),
        (200, 409) | (409, 200)
    ));
    let allowed = allowed.status().is_success();
    w.find("turn finished after decision", common::turn_completed)
        .await;
    let record = receipt(&t, id).await;
    let expected = if allowed {
        ApprovalResolution::Allowed {
            reason: ApprovalGrantReason::Human,
            scope: ApprovalScope::Once,
        }
    } else {
        ApprovalResolution::Denied {
            reason: ApprovalDenialReason::Human,
        }
    };
    assert_eq!(record.receipt.resolution(), Some(expected));
    assert_eq!(
        marker_exists(&t),
        allowed
    );
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    assert_eq!(
        receipt(&t, id).await
            .receipt
            .resolution(),
        Some(expected)
    );

    // The next request has a fresh identity and is independently authorized.
    if allowed {
        std::fs::remove_file(t.home.path().join(".github/approval-marker")).unwrap();
    }
    let second = ask_marker(&t, &mut w, &agent).await;
    assert_ne!(&second.id, id);
    assert_eq!(answer(&t, &second, "允许").await.status(), 200);
    w.turn_completed().await;
    let second_record = receipt(&t, &second.id).await;
    assert_ne!(second_record.receipt.key(), record.receipt.key());
    assert_eq!(
        second_record.receipt.resolution(),
        Some(ApprovalResolution::Allowed {
            reason: ApprovalGrantReason::Human,
            scope: ApprovalScope::Once,
        })
    );
    assert!(marker_exists(&t));
}

#[tokio::test]
async fn dismissal_is_terminal_and_never_executes_the_marker() {
    let (t, _agent, mut w, item) = asked(json!({})).await;
    assert_eq!(
        t.post(&format!("/v1/questions/{}/dismiss", item.id), json!({}))
            .await
            .status(),
        204
    );
    w.find("turn finished after dismissal", common::turn_completed)
        .await;
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    assert_eq!(
        receipt(&t, &item.id).await
            .receipt
            .resolution(),
        Some(ApprovalResolution::Denied {
            reason: ApprovalDenialReason::Dismissed
        })
    );
    assert!(!marker_exists(&t));
}

#[tokio::test]
async fn human_cancel_revokes_the_waiter_and_late_answer_cannot_execute() {
    let (t, agent, mut w, item) = asked(json!({})).await;
    t.post(&format!("/v1/agents/{}/cancel", agent.id), json!({}))
        .await
        .error_for_status()
        .unwrap();
    w.find("cancelled approval", |event| {
        matches!(&event.kind,
        EventKind::HumanDismissed { id } if id == &item.id)
    })
    .await;
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    let record = receipt(&t, &item.id).await;
    assert_eq!(
        record.receipt.resolution(),
        Some(ApprovalResolution::Cancelled {
            reason: ApprovalCancellationReason::Human,
        })
    );
    assert!(!marker_exists(&t));
}

#[tokio::test]
async fn vendor_process_disconnect_closes_the_waiter() {
    let (t, agent, mut w) = session(json!({})).await;
    t.send(agent.id, "[tool-disconnect-marker]").await;
    let asked = w
        .until(
            "approval before actual process exit",
            |event| matches!(&event.kind, EventKind::HumanAsked { item } if item.from == agent.id),
        )
        .await;
    let EventKind::HumanAsked { item } = asked.kind else {
        unreachable!()
    };
    std::fs::write(t.home.path().join("disconnect-now"), b"exit").unwrap();
    w.until("disconnected approval closed", |event| {
        matches!(&event.kind,
        EventKind::HumanDismissed { id } if id == &item.id)
    })
    .await;
    let record = receipt(&t, &item.id).await;
    assert_eq!(
        record.receipt.resolution(),
        Some(ApprovalResolution::Cancelled {
            reason: ApprovalCancellationReason::Disconnected,
        })
    );
    assert!(record.receipt.delivery().is_none_or(|delivery| matches!(
        delivery.evidence,
        DeliveryEvidence::Unknown { .. } | DeliveryEvidence::WriteFailed { .. }
    )));
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    assert!(!marker_exists(&t));
}

#[tokio::test]
async fn restart_fails_closed_for_a_durable_card_without_its_waiter() {
    use crossagents_core::human::ApprovalRecord;
    use crossagents_core::tool_lifecycle::{ApprovalReceipt, ApprovalRequestId};
    use crossagents_hub::HubConfig;

    let (t, _agent, _w, item) = asked(json!({})).await;
    let store = t.hub.bus.store().clone();
    let live = store.approval_for_card(&item.id).await.unwrap().unwrap();
    t.hub.shutdown();
    t.hub.wait().await.unwrap();

    // The durable crash window: the old process committed the card and request
    // record but vanished before the waiter could be recovered by a new Hub.
    let mut orphan_key = live.receipt.key().clone();
    orphan_key.request_id = ApprovalRequestId::new();
    let mut orphan = item;
    orphan.id = "orphan-approval".into();
    orphan.timeout_at = Some(chrono::Utc::now() + chrono::Duration::minutes(10));
    let pending = ApprovalRecord {
        receipt: ApprovalReceipt::new(orphan_key.clone()),
        card_id: Some(orphan.id.clone()),
        deadline: orphan.timeout_at,
        vendor_request: Some(("orphan-vendor".into(), None)),
        ..live
    };
    let store = crossagents_store_sqlite::SqliteStore::open(&t.paths.db())
        .await
        .unwrap();
    store
        .insert_approval(&pending, Some(&orphan))
        .await
        .unwrap();
    store.close().await;

    let mut config = HubConfig::new(t.paths.clone(), 0);
    config.plugins = common::mock_plugins();
    common::native::codex(&mut config);
    config.mcp_command = Some(Vec::new());
    let hub = crossagents_hub::start(config).await.unwrap();
    let recovered = TestHub {
        base: format!("http://{}", hub.addr),
        hub,
        client: reqwest::Client::new(),
        paths: t.paths,
        home: t.home,
        permit: t.permit,
    };
    let record = recovered
        .hub
        .bus
        .store()
        .get_approval(&orphan_key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        record.receipt.resolution(),
        Some(ApprovalResolution::Denied {
            reason: ApprovalDenialReason::RecoveryUnavailable,
        })
    );
    assert_eq!(answer(&recovered, &orphan, "允许").await.status(), 409);
    let open: Value = recovered.get("/v1/questions").await.json().await.unwrap();
    assert!(
        open["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["id"] != orphan.id)
    );
    assert!(
        !recovered
            .home
            .path()
            .join(".github/approval-marker")
            .exists()
    );
}

#[tokio::test]
async fn guard_policy_receipt_and_ordinary_question_late_answer_keep_their_semantics() {
    let (t, agent, mut w) = session(json!({"human_ask": "deny"})).await;
    t.send(agent.id, "[tool-marker]").await;
    let denied = w
        .until("guard policy refuses without a card", |event| {
            matches!(&event.kind,
        EventKind::AgentApprovalResolved { id, resolution: ApprovalResolution::Denied {
            reason: ApprovalDenialReason::Policy
        }, .. } if *id == agent.id)
        })
        .await;
    let EventKind::AgentApprovalResolved { key, .. } = denied.kind else {
        unreachable!()
    };
    w.find("policy refusal response", |event| {
        matches!(&event.kind,
        EventKind::AgentApprovalDelivered { key: delivered, delivery, .. }
            if delivered == &key && delivery.action == PermissionDecision::Deny)
    })
    .await;
    w.find("refused turn ended", common::turn_completed).await;
    assert!(!marker_exists(&t));
    assert!(
        !w.seen
            .iter()
            .any(|event| matches!(event.kind, EventKind::HumanAsked { .. }))
    );

    t.send(agent.id, "[tool git status]").await;
    w.until("safe policy allows", |event| {
        matches!(&event.kind,
        EventKind::AgentApprovalResolved { id, resolution: ApprovalResolution::Allowed {
            reason: ApprovalGrantReason::Policy, scope: ApprovalScope::Once
        }, .. } if *id == agent.id)
    })
    .await;
    w.turn_completed().await;

    let now = chrono::Utc::now();
    let ordinary = HumanItem {
        id: "ordinary-defaulted".into(),
        kind: crossagents_core::HumanItemKind::Question,
        from: agent.id,
        run_id: None,
        task_id: None,
        text: "Which option?".into(),
        detail: None,
        options: vec!["first".into(), "second".into()],
        default: Some("first".into()),
        timeout_at: Some(now - chrono::Duration::seconds(1)),
        status: HumanItemStatus::Defaulted,
        answer: Some("first".into()),
        answered_at: Some(now),
        action: None,
        created_at: now - chrono::Duration::seconds(2),
    };
    t.hub.bus.store().put_human_item(&ordinary).await.unwrap();
    let late = answer(&t, &ordinary, "second").await;
    assert_eq!(late.status(), 200);
    let updated: HumanItem = late.json().await.unwrap();
    assert_eq!(updated.status, HumanItemStatus::Answered);
    assert_eq!(updated.answer.as_deref(), Some("second"));
}

#[tokio::test]
async fn dangerous_commands_wait_for_the_person() {
    let t = start().await;
    let cx: Value = t.post_json_expect(
            "/v1/agents",
            json!({ "name": "cx", "plugin": "codex", "model": "mock-codex",
                    "cwd": t.home.path().display().to_string(), "config": { "permission": "guard" } }), 201).await;
    let cx_id = cx["id"].as_str().unwrap();
    let mut w = t.watch().await;

    // Safe: allowed at once, nobody asked.
    let mut safe = vec![("[tool cargo test --workspace]", "accept")];
    if cfg!(unix) {
        safe.push(("[tool-argv /bin/cat .github/workflows/ci.yml]", "approved"));
    }
    for (index, (command, decision)) in safe.iter().enumerate() {
        t.send(cx_id, command).await;
        let event = w
            .until("safe command decision", |e| {
                common::turn_completed(e) || matches!(e.kind, EventKind::HumanAsked { .. })
            })
            .await;
        assert!(
            common::turn_completed(&event),
            "unexpected approval for {command}"
        );
        assert_eq!(w.output().matches("permission=").count(), index + 1);
        assert!(
            last_permission(&w.output()).starts_with(*decision),
            "{}",
            w.output()
        );
    }
    assert!(
        !w.seen
            .iter()
            .any(|e| matches!(e.kind, EventKind::HumanAsked { .. }))
    );

    // Dangerous: the person is asked, and their answer decides.
    let denied = [
        "git push origin main",
        "echo x > .github/workflows/ci.yml",
        "cat .github/workflows/ci.yml; git push origin main",
        "/bin/cat .github/workflows/ci.yml",
        "-reason /bin/cat .github/workflows/ci.yml",
        "rg -n 'ARCH|arch-guard|check.*guard' .github/workflows/ci.yml | head",
        r#"/bin/zsh -lc "rustfmt --edition 2024 crates/hub/tests/messaging.rs crates/orchestrator/src/tests_segments/tests_address.rs; git diff --check; git status --short; command -v node; command -v crossagents; rg -n 'ARCH|arch-guard|check.*guard' .github/workflows/ci.yml | head""#,
    ];
    for (index, command) in denied.into_iter().enumerate() {
        t.send(cx_id, &format!("[tool {command}]")).await;
        let asked = w
            .until("guarded command decision", |e| {
                matches!(e.kind, EventKind::HumanAsked { .. }) || common::turn_completed(e)
            })
            .await;
        let EventKind::HumanAsked { item } = asked.kind else {
            panic!("missing approval for {command}")
        };
        let display = command.strip_prefix("-reason ").unwrap_or(command);
        assert!(item.text.contains(display), "{}", item.text);
        assert_eq!(item.options, ["允许", "拒绝"]);
        t.post_expect(
                &format!("/v1/questions/{}/answer", item.id),
                json!({ "answer": "拒绝" }), 200).await;
        while w.output().matches("permission=").count() < safe.len() + index + 1 {
            w.turn_completed().await;
        }
        assert!(
            last_permission(&w.output()).starts_with("decline"),
            "{}",
            w.output()
        );
    }

    // Allowing goes ahead.
    t.send(cx_id, "[tool npm publish]").await;
    let asked = w
        .until("approval asked", |e| {
            matches!(&e.kind, EventKind::HumanAsked { item } if item.text.contains("npm publish"))
        })
        .await;
    let EventKind::HumanAsked { item } = asked.kind else {
        unreachable!()
    };
    let answered: Value = t.post_json(
            &format!("/v1/questions/{}/answer", item.id),
            json!({ "answer": "允许" }),
        ).await;
    assert_eq!(answered["status"], "answered");
    while w.output().matches("permission=").count() < safe.len() + denied.len() + 1 {
        w.turn_completed().await;
    }
    assert!(
        last_permission(&w.output()).starts_with("accept"),
        "{}",
        w.output()
    );
}

/// What the latest `permission=` said.
fn last_permission(output: &str) -> &str {
    output.rsplit("permission=").next().unwrap_or_default()
}
