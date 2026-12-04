use crossagents_core::{
    AgentId, HumanItem, HumanItemKind, HumanItemStatus, MessageId, NoticeClass, PendingNotice,
    Store,
};

use crate::{SqliteStore, time_from};

#[tokio::test]
async fn mark_notices_carried_skips_notice_updated_after_read() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let agent = AgentId::new();
    let t1 = time_from("2026-01-01T00:00:00Z").unwrap();
    let t2 = time_from("2026-01-01T00:01:00Z").unwrap();

    store
        .upsert_pending_notice(&PendingNotice {
            agent,
            topic: "build".into(),
            line: "old line".into(),
            class: NoticeClass::Decide,
            first_at: t1,
            updated_at: t1,
            carried_by: None,
            wake_tries: 0,
        })
        .await
        .unwrap();
    store
        .upsert_pending_notice(&PendingNotice {
            agent,
            topic: "other".into(),
            line: "other line".into(),
            class: NoticeClass::Batch,
            first_at: t1,
            updated_at: t1,
            carried_by: None,
            wake_tries: 0,
        })
        .await
        .unwrap();

    let read_versions: Vec<_> = store
        .list_pending_notices(Some(agent))
        .await
        .unwrap()
        .into_iter()
        .map(|n| (n.topic, n.updated_at))
        .collect();
    assert_eq!(read_versions.len(), 2);

    // Concurrent update after read bumps updated_at on "build" and clears carried_by.
    store
        .upsert_pending_notice(&PendingNotice {
            agent,
            topic: "build".into(),
            line: "newer line".into(),
            class: NoticeClass::Decide,
            first_at: t2,
            updated_at: t2,
            carried_by: None,
            wake_tries: 0,
        })
        .await
        .unwrap();

    // Carrying the stale snapshot must stamp "other" (unchanged) and leave "build" unstamped.
    let msg = MessageId::new();
    store
        .mark_notices_carried(agent, &read_versions, msg)
        .await
        .unwrap();

    let listed = store.list_pending_notices(Some(agent)).await.unwrap();
    let build = listed.iter().find(|n| n.topic == "build").unwrap();
    let other = listed.iter().find(|n| n.topic == "other").unwrap();
    assert_eq!(build.line, "newer line");
    assert_eq!(build.updated_at, t2);
    assert_eq!(build.carried_by, None);
    assert_eq!(other.carried_by, Some(msg));

    // Settling the message must delete "other" but keep the newer "build" notice.
    store.settle_carried_notices(msg, true).await.unwrap();
    let remaining = store.list_pending_notices(Some(agent)).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].topic, "build");
    assert_eq!(remaining[0].line, "newer line");
    assert_eq!(remaining[0].updated_at, t2);
    assert_eq!(remaining[0].carried_by, None);
}

#[tokio::test]
async fn put_human_item_persists_status_column_and_round_trips() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let agent = AgentId::new();
    let created_at = time_from("2026-01-01T00:00:00Z").unwrap();

    let open = HumanItem {
        id: "q-open".into(),
        kind: HumanItemKind::Question,
        from: agent,
        run_id: None,
        task_id: None,
        text: "Proceed?".into(),
        detail: None,
        options: vec!["Yes".into(), "No".into()],
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at,
    };
    let answered = HumanItem {
        id: "q-answered".into(),
        status: HumanItemStatus::Answered,
        answer: Some("Yes".into()),
        answered_at: Some(created_at),
        ..open.clone()
    };

    store.put_human_item(&open).await.unwrap();
    store.put_human_item(&answered).await.unwrap();

    assert_eq!(store.get_human_item("q-open").await.unwrap(), open);
    assert_eq!(store.get_human_item("q-answered").await.unwrap(), answered);
    assert_eq!(store.list_human_items(true).await.unwrap(), vec![open]);
    assert_eq!(store.list_human_items(false).await.unwrap().len(), 2);
}

#[tokio::test]
async fn release_stranded_notices_clears_unparseable_carriers_and_keeps_live_ones() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let agent = AgentId::new();
    let at = time_from("2026-01-01T00:00:00Z").unwrap();
    for topic in ["live", "dead", "garbage"] {
        store
            .upsert_pending_notice(&PendingNotice {
                agent,
                topic: topic.into(),
                line: format!("{topic} line"),
                class: NoticeClass::Batch,
                first_at: at,
                updated_at: at,
                carried_by: None,
                wake_tries: 0,
            })
            .await
            .unwrap();
    }
    let (live, dead) = (MessageId::new(), MessageId::new());
    for (topic, carrier) in [
        ("live", live.to_string()),
        ("dead", dead.to_string()),
        ("garbage", "not-a-message-id".to_owned()),
    ] {
        sqlx::query("UPDATE pending_notices SET carried_by = ?1 WHERE agent = ?2 AND topic = ?3")
            .bind(carrier)
            .bind(agent.to_string())
            .bind(topic)
            .execute(store.pool())
            .await
            .unwrap();
    }

    store.release_stranded_notices(&[live]).await.unwrap();

    let carriers: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT topic, carried_by FROM pending_notices ORDER BY topic")
            .fetch_all(store.pool())
            .await
            .unwrap();
    assert_eq!(
        carriers,
        vec![
            ("dead".to_owned(), None),
            ("garbage".to_owned(), None),
            ("live".to_owned(), Some(live.to_string())),
        ]
    );
}

#[tokio::test]
async fn approval_receipt_is_single_settlement_with_independent_delivery() {
    use chrono::Utc;
    use crossagents_core::PermissionDecision;
    use crossagents_core::human::{ApprovalRecord, HumanAction};
    use crossagents_core::tool_lifecycle::{
        ApprovalDelivery, ApprovalDenialReason, ApprovalGrantReason, ApprovalKey, ApprovalReceipt,
        ApprovalRequestId, ApprovalResolution, ApprovalScope, DeliveryEvidence, MergeResult,
        SessionInstanceId,
    };

    let store = SqliteStore::open_in_memory().await.unwrap();
    let key = ApprovalKey {
        agent_id: AgentId::new(),
        session_instance_id: SessionInstanceId::new(),
        message_id: None,
        request_id: ApprovalRequestId::new(),
    };
    let now = Utc::now();
    let deadline = now + chrono::Duration::minutes(1);
    let card = HumanItem {
        id: "a-receipt".into(),
        kind: HumanItemKind::Question,
        from: key.agent_id,
        run_id: None,
        task_id: None,
        text: "Proceed?".into(),
        detail: None,
        options: vec!["允许".into(), "拒绝".into()],
        default: Some("拒绝".into()),
        timeout_at: Some(deadline),
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: Some(HumanAction::Approval),
        created_at: now,
    };
    let record = ApprovalRecord {
        receipt: ApprovalReceipt::new(key.clone()),
        card_id: Some(card.id.clone()),
        deadline: card.timeout_at,
        kind: "command".into(),
        title: "fixture".into(),
        vendor_request: Some(("rpc-42".into(), Some("turn-1".into()))),
    };
    store.insert_approval(&record, Some(&card)).await.unwrap();

    // A replay of the same vendor request after adoption cannot create another
    // authorizable card even if its local callback id was freshly minted.
    let replay_card = HumanItem {
        id: "replayed".into(),
        ..card.clone()
    };
    let replay_key = ApprovalKey {
        request_id: ApprovalRequestId::new(),
        ..key.clone()
    };
    let replay = ApprovalRecord {
        receipt: ApprovalReceipt::new(replay_key),
        card_id: Some(replay_card.id.clone()),
        ..record.clone()
    };
    assert!(matches!(
        store.insert_approval(&replay, Some(&replay_card)).await,
        Err(crossagents_core::CoreError::Conflict(_))
    ));
    assert!(store.get_human_item(&replay_card.id).await.is_err());

    let allow = ApprovalResolution::Allowed {
        reason: ApprovalGrantReason::Human,
        scope: ApprovalScope::Once,
    };
    let deny = ApprovalResolution::Denied {
        reason: ApprovalDenialReason::Human,
    };
    let (first, second) = tokio::join!(
        store.settle_approval(&key, allow),
        store.settle_approval(&key, deny),
    );
    let first = first.unwrap();
    let second = second.unwrap();
    assert_ne!(first.is_some(), second.is_some());
    let committed = first.or(second).unwrap();
    assert_eq!(committed.record.receipt.delivery(), None);
    assert_eq!(
        store.approval_for_card(&card.id).await.unwrap(),
        Some(committed.record.clone())
    );
    assert!(store.pending_approvals().await.unwrap().is_empty());
    assert!(store.put_human_item(&card).await.is_err());
    assert_eq!(
        store.get_human_item(&card.id).await.unwrap(),
        committed.card.unwrap()
    );
    // Even card deletion (for example, a deleted run) cannot let the generic
    // human-item upsert recreate an authorizable approval.
    sqlx::query("DELETE FROM human_items WHERE id = ?")
        .bind(&card.id)
        .execute(store.pool())
        .await
        .unwrap();
    assert!(store.put_human_item(&card).await.is_err());

    // A successful write is separate from the decision, even when action differs.
    let delivery = ApprovalDelivery {
        action: PermissionDecision::Deny,
        evidence: DeliveryEvidence::Written,
    };
    assert_eq!(
        store
            .record_approval_delivery(&key, delivery)
            .await
            .unwrap(),
        MergeResult::Applied
    );
    let saved = store.get_approval(&key).await.unwrap().unwrap();
    assert_eq!(
        saved.receipt.resolution(),
        committed.record.receipt.resolution()
    );
    assert_eq!(saved.receipt.delivery(), Some(delivery));
    assert!(store.settle_approval(&key, allow).await.unwrap().is_none());

    // A late allow is denied by the store even if the expiration sweep never ran.
    let expired_key = ApprovalKey {
        request_id: ApprovalRequestId::new(),
        ..key
    };
    let expired_card = HumanItem {
        id: "a-expired".into(),
        timeout_at: Some(now - chrono::Duration::milliseconds(1)),
        ..card
    };
    let expired_record = ApprovalRecord {
        receipt: ApprovalReceipt::new(expired_key.clone()),
        card_id: Some(expired_card.id.clone()),
        deadline: expired_card.timeout_at,
        kind: "command".into(),
        title: "fixture".into(),
        vendor_request: None,
    };
    store
        .insert_approval(&expired_record, Some(&expired_card))
        .await
        .unwrap();
    let expired = store
        .settle_approval(&expired_key, allow)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        expired.record.receipt.resolution(),
        Some(ApprovalResolution::Denied {
            reason: ApprovalDenialReason::Expired,
        })
    );
    assert_eq!(expired.card.unwrap().status, HumanItemStatus::Defaulted);
    assert!(
        store
            .settle_approval(&expired_key, allow)
            .await
            .unwrap()
            .is_none()
    );
}
