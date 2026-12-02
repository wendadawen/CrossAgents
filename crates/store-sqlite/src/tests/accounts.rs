use std::path::PathBuf;

use chrono::Utc;
use crossagents_core::{
    Account, AccountApi, Agent, AgentId, AgentStatus, CoreError, EgressRecord, NameSource, Store,
};

use crate::{SqliteStore, time_from};

#[tokio::test]
async fn context_windows_are_written_overwritten_and_dropped_with_the_account() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    assert!(
        store
            .context_windows("claude", "a")
            .await
            .unwrap()
            .is_empty()
    );
    store
        .record_context_window("claude", "a", "opus", 200_000)
        .await
        .unwrap();
    store
        .record_context_window("claude", "a", "claude-opus-5-5", 1_000_000)
        .await
        .unwrap();
    store
        .record_context_window("claude", "a", "opus", 1_000_000)
        .await
        .unwrap();
    store
        .record_context_window("claude", "b", "opus", 5)
        .await
        .unwrap();
    let got = store.context_windows("claude", "a").await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got["opus"], 1_000_000);
    assert_eq!(got["claude-opus-5-5"], 1_000_000);
    assert_eq!(
        store.context_windows("claude", "b").await.unwrap()["opus"],
        5
    );
    assert!(
        store
            .context_windows("codex", "a")
            .await
            .unwrap()
            .is_empty()
    );
    let account = Account {
        id: "a".into(),
        provider: "claude".into(),
        label: "A".into(),
        home: PathBuf::from("/tmp/a"),
        api: None,
        egress: None,
        proxy: None,
        created_at: time_from(&Utc::now().to_rfc3339()).unwrap(),
    };
    store.insert_account(&account).await.unwrap();
    store.delete_account("a").await.unwrap();
    assert!(
        store
            .context_windows("claude", "a")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.context_windows("claude", "b").await.unwrap().len(), 1);
}

#[tokio::test]
async fn egress_records_survive_reopening_and_are_account_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("egress.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let record = EgressRecord {
        account: "work".into(),
        egress_ip: Some("192.0.2.1".into()),
        asn: Some("AS1".into()),
        country: Some("US".into()),
        at: Utc::now(),
    };
    store.insert_egress_record(&record).await.unwrap();
    store.close().await;
    let reopened = SqliteStore::open(&path).await.unwrap();
    assert_eq!(
        reopened.list_egress_records("work").await.unwrap(),
        vec![record]
    );
    assert!(
        reopened
            .list_egress_records("other")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn rename_account_atomically_updates_account_egress_models_and_agents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rename.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let account = Account {
        api: None,
        egress: None,
        proxy: None,
        id: "old-id".into(),
        provider: "claude".into(),
        label: "Old".into(),
        home: PathBuf::from("/tmp/old-id"),
        created_at: Utc::now(),
    };
    store.insert_account(&account).await.unwrap();
    store
        .insert_egress_record(&EgressRecord {
            account: "old-id".into(),
            egress_ip: Some("198.51.100.1".into()),
            asn: None,
            country: Some("US".into()),
            at: Utc::now(),
        })
        .await
        .unwrap();
    store
        .record_unavailable_model("claude", "old-id", "claude-3-5", "quota")
        .await
        .unwrap();
    store
        .record_context_window("claude", "old-id", "opus", 1_000_000)
        .await
        .unwrap();
    let agent_id = AgentId::new();
    let now = Utc::now();
    let agent = Agent {
        id: agent_id,
        name: "w1".into(),
        name_source: NameSource::Chosen,
        plugin: "claude".into(),
        driver: None,
        model: None,
        home: PathBuf::from("/tmp/w1"),
        cwd: PathBuf::from("/tmp/cwd"),
        config: serde_json::json!({ "account": "old-id", "extra": true }),
        status: AgentStatus::Stopped,
        created_at: now,
        updated_at: now,
        topic: None,
        archived_at: None,
    };
    store.insert_agent(&agent).await.unwrap();

    let renamed = Account {
        id: "new-id".into(),
        label: "New".into(),
        home: PathBuf::from("/tmp/new-id"),
        ..account.clone()
    };
    store.rename_account("old-id", &renamed).await.unwrap();

    assert!(store.get_account("old-id").await.is_err());
    assert_eq!(store.get_account("new-id").await.unwrap().label, "New");
    assert_eq!(store.list_egress_records("new-id").await.unwrap().len(), 1);
    assert!(store.list_egress_records("old-id").await.unwrap().is_empty());
    assert_eq!(
        store
            .unavailable_model("claude", "new-id", "claude-3-5")
            .await
            .unwrap()
            .as_deref(),
        Some("quota")
    );
    assert_eq!(
        store.context_windows("claude", "new-id").await.unwrap()["opus"],
        1_000_000
    );
    assert!(
        store
            .context_windows("claude", "old-id")
            .await
            .unwrap()
            .is_empty()
    );
    let reloaded = store.get_agent(agent_id).await.unwrap();
    assert_eq!(reloaded.config["account"], "new-id");
    assert_eq!(reloaded.config["extra"], true);
}

#[tokio::test]
async fn unavailable_model_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let store = SqliteStore::open(&path).await.unwrap();
    store
        .record_unavailable_model("plugin", "account", "model", "original error")
        .await
        .unwrap();
    store.close().await;
    let store = SqliteStore::open(&path).await.unwrap();
    assert_eq!(
        store
            .unavailable_model("plugin", "account", "model")
            .await
            .unwrap()
            .as_deref(),
        Some("original error")
    );
    assert_eq!(
        store
            .unavailable_model("plugin", "other", "model")
            .await
            .unwrap(),
        None
    );
    store
        .clear_unavailable_model("plugin", "account", "model")
        .await
        .unwrap();
    assert_eq!(
        store
            .unavailable_model("plugin", "account", "model")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn accounts_round_trip() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let account = Account {
        api: None,
        egress: None,
        proxy: None,
        id: "codex-main".into(),
        provider: "codex".into(),
        label: "main".into(),
        home: PathBuf::from("/home/u/.codex"),
        created_at: time_from(&Utc::now().to_rfc3339()).unwrap(),
    };
    store.insert_account(&account).await.unwrap();
    assert!(matches!(
        store.insert_account(&account).await,
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(store.get_account("codex-main").await.unwrap(), account);
    // A relay account keeps its endpoint, hint and model list, and no key.
    let relay = Account {
        api: Some(AccountApi {
            base_url: "https://relay.example.com".into(),
            key_hint: Some("wxyz".into()),
            models: vec!["m1".into()],
        }),
        id: "claude-relay".into(),
        provider: "claude".into(),
        ..account.clone()
    };
    store.insert_account(&relay).await.unwrap();
    assert_eq!(store.get_account("claude-relay").await.unwrap(), relay);
    store.delete_account("claude-relay").await.unwrap();
    assert_eq!(store.list_accounts().await.unwrap(), vec![account]);
    store.delete_account("codex-main").await.unwrap();
    assert!(matches!(
        store.get_account("codex-main").await,
        Err(CoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn delete_account_cleans_associated_models_egress_and_context_windows() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let make = |id: &str| Account {
        api: None,
        egress: None,
        proxy: None,
        id: id.into(),
        provider: "claude".into(),
        label: id.into(),
        home: PathBuf::from(format!("/tmp/{id}")),
        created_at: time_from(&Utc::now().to_rfc3339()).unwrap(),
    };
    store.insert_account(&make("acct-a")).await.unwrap();
    store.insert_account(&make("acct-b")).await.unwrap();

    for acct in ["acct-a", "acct-b"] {
        store
            .record_context_window("claude", acct, "opus", 200_000)
            .await
            .unwrap();
        store
            .record_unavailable_model("claude", acct, "sonnet", "rate limit")
            .await
            .unwrap();
        store
            .insert_egress_record(&EgressRecord {
                account: acct.into(),
                egress_ip: Some("192.0.2.1".into()),
                asn: None,
                country: Some("US".into()),
                at: Utc::now(),
            })
            .await
            .unwrap();
    }

    store.delete_account("acct-a").await.unwrap();

    assert!(store.context_windows("claude", "acct-a").await.unwrap().is_empty());
    assert_eq!(
        store.unavailable_model("claude", "acct-a", "sonnet").await.unwrap(),
        None
    );
    assert!(store.list_egress_records("acct-a").await.unwrap().is_empty());

    assert_eq!(store.context_windows("claude", "acct-b").await.unwrap().len(), 1);
    assert_eq!(
        store
            .unavailable_model("claude", "acct-b", "sonnet")
            .await
            .unwrap()
            .as_deref(),
        Some("rate limit")
    );
    assert_eq!(store.list_egress_records("acct-b").await.unwrap().len(), 1);
}
