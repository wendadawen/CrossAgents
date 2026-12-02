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
