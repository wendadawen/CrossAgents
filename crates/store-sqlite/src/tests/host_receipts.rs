use crossagents_core::driver::host_delivery::{
    HostCommit, HostCommitJournal, HostCursor, HostReceipt, HostReceiptKind, HostSource,
    HostUnknownBoundary, HostUnknownBoundaryKind,
};

use crate::SqliteStore;

fn receipt(source: &HostSource, first: u64, last: u64, kind: HostReceiptKind) -> HostReceipt {
    HostReceipt {
        source: source.clone(),
        first,
        last,
        kind,
    }
}

#[tokio::test]
async fn sqlite_receipts_are_contiguous_durable_and_scoped_to_a_physical_epoch() {
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("receipts.sqlite");
    let store = SqliteStore::open(&db).await.unwrap();
    let source = HostSource {
        id: "fixture".into(),
        started_at: chrono::Utc::now(),
    };
    assert!(
        store
            .commit(&receipt(&source, 3, 3, HostReceiptKind::DeliveryUnknown))
            .await
            .is_err()
    );
    assert_eq!(store.frontier(&source).await.unwrap(), 0);
    let missing = receipt(&source, 1, 9, HostReceiptKind::ReplayEvicted);
    assert_eq!(store.commit(&missing).await.unwrap(), HostCommit::Recorded);
    let unknown = HostUnknownBoundary {
        source: source.clone(),
        frontier: 9,
        kind: HostUnknownBoundaryKind::ConnectionLost,
    };
    store.record_unknown_boundary(&unknown).await.unwrap();
    assert_eq!(store.frontier(&source).await.unwrap(), 9);
    let delta = receipt(&source, 10, 10, HostReceiptKind::DeliveryUnknown);
    assert_eq!(store.commit(&delta).await.unwrap(), HostCommit::Recorded);
    store.close().await;
    assert!(
        store
            .commit(&receipt(&source, 11, 11, HostReceiptKind::DeliveryUnknown))
            .await
            .is_err()
    );
    let reopened = SqliteStore::open(&db).await.unwrap();
    assert_eq!(
        reopened.host_unknown_boundaries(&source).await.unwrap(),
        [unknown]
    );
    assert_eq!(
        reopened.commit(&delta).await.unwrap(),
        HostCommit::PreviouslyRecorded
    );
    let cursor = HostCursor {
        source: source.clone(),
        seq: 10,
    };
    reopened.record_suppressed_replay(&cursor).await.unwrap();
    reopened.record_suppressed_replay(&cursor).await.unwrap();
    assert_eq!(
        reopened.host_suppressed_replays(&source).await.unwrap(),
        [cursor]
    );
    assert_eq!(
        reopened.host_delivery_receipts(&source).await.unwrap(),
        [missing, delta]
    );
    let new_source = HostSource {
        started_at: source.started_at + chrono::Duration::seconds(1),
        ..source.clone()
    };
    assert_eq!(reopened.frontier(&new_source).await.unwrap(), 0);
    assert_eq!(
        reopened
            .commit(&receipt(
                &new_source,
                1,
                1,
                HostReceiptKind::DeliveryUnknown
            ))
            .await
            .unwrap(),
        HostCommit::Recorded
    );
}
