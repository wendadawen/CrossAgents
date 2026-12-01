use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use crossagents_core::{
    Agent, AgentId, AgentKey, AgentStatus, CoreError, DeliveryState, DeliveryStatus, Driver,
    DriverSession, EventBus, EventKind, MessageId, MessageSource, NameSource, NoticeClass,
    PendingNotice, Prompt, SessionEvent, SessionEventKind, SessionSpec, StopReason, Store,
};
use crossagents_plugins::PluginRegistry;
use tokio::sync::{Notify, mpsc};

use super::controls::effort_of;
use super::inbox::{CLIENT_HISTORY, ClientEntry, ClientLog, Delivery, Inbox, Settled};
use super::lifecycle::{Live, SessionExtras, SessionSetup};
use super::notices::compose_notices;
use super::stream::{learn_model_result, unavailable_model_error};
use super::{Channels, Runtime};

fn queued(inbox: &Inbox) -> usize {
    inbox.waiting.lock().unwrap().len()
}

#[test]
fn a_running_turn_keeps_the_queue_open_and_a_closed_one_hands_out_nothing() {
    let inbox = Inbox::default();
    inbox.push((MessageId::new(), Prompt::text("one")), false);
    assert!(
        inbox.pop_turn().is_some(),
        "the first message starts a turn"
    );
    assert!(
        !inbox.close_if_idle(),
        "a running turn keeps the queue open"
    );
    assert!(!inbox.is_closed());
    inbox.finish_turn();
    inbox.push((MessageId::new(), Prompt::text("two")), false);
    assert!(inbox.close_if_idle(), "idle again: the queue closes");
    assert!(inbox.is_closed());
    assert!(
        inbox.pop_turn().is_none(),
        "a closed queue starts no turn, so the message is not taken by the old session"
    );
    assert_eq!(
        queued(&inbox),
        1,
        "what waits stays for the session that takes it over"
    );
}

#[test]
fn a_queue_taken_over_is_reopened_with_its_messages() {
    let old = Inbox::default();
    let new = Inbox::default();
    old.push((MessageId::new(), Prompt::text("waiting")), false);
    assert!(old.close_if_idle());
    new.take_from(&old);
    assert_eq!(queued(&new), 1);
    assert_eq!(queued(&old), 0);
    new.closed.store(false, Ordering::SeqCst);
    assert!(
        new.pop_turn().is_some(),
        "the new session starts with the carried message"
    );
}

const INCIDENT: &str = "400 model [deepseek-v4.1-flash-sg] service info not found (01a1b1fcef287ba683c3c502e76f1bb3/29fac42c-1b53-4461-8bab-4f8b3c92723f)\nCurrently supported models for your account:\n  - hy4free\n  - hy4std\n  - hy3\n  - hy3-x\n  - deepseek-v4.1-flash\n  - glm-5.3\n  - glm-5.3-flash\n  - glm-5.2\n  - space-bunny\n  - minimax-m3.1-flash\n  - minimax-m2.7\n  - kimi-k3.1-pro\n  - kimi-k3-1\n  - kimi-k2.8-preview\n  - deepseek-v4-pro\n  - step-5-preview\n  - mimo-v2.6-pro\nPlease use --model <model_id> to specify a valid model.";

#[test]
fn unavailable_errors_are_distinct_from_rate_limits() {
    for error in [
        INCIDENT,
        "MODEL NOT FOUND",
        "invalid model",
        "unknown model",
        "unsupported model",
    ] {
        assert!(unavailable_model_error(error), "{error}");
    }
    for error in [
        "429 rate limit: model not found",
        "too many requests",
        "500 internal error",
        r#"invalid model selection (--model "gemini-4-neon-xhigh" --effort "medium"): --model gemini-4-neon-xhigh conflicts with --effort=medium"#,
        r#"invalid model selection (--model "gemini-4-neon" --effort "max"): gemini-4-neon has no "max" effort (available: low, medium, high, xhigh)"#,
        r#"invalid model selection (--model "auto" --effort "medium"): --effort is not supported for model "auto""#,
        r#"invalid model selection (--model "gemini-4-neon" --effort "bogus"): invalid --effort "bogus" (valid: low, medium, high, xhigh, max)"#,
    ] {
        assert!(!unavailable_model_error(error), "{error}");
    }
}

#[tokio::test]
async fn learned_failure_refuses_until_a_successful_turn() {
    let store = Arc::new(
        crossagents_store_sqlite::SqliteStore::open_in_memory()
            .await
            .unwrap(),
    );
    let bus = EventBus::new(store.clone());
    let agent: Agent = serde_json::from_value(serde_json::json!({
        "id": AgentId::new(), "name": "Hazel", "plugin": "codebuddy", "driver": null,
        "model": "deepseek-v4.1-flash-sg", "role": "worker", "home": ".", "cwd": ".", "config": {"account": "site"},
        "status": "idle", "created_at": chrono::Utc::now()
    })).unwrap();
    learn_model_result(&bus, Some(&agent), StopReason::Error, Some(INCIDENT)).await;
    let reason = crossagents_orchestrator::approval::unusable_for(store.as_ref(), &agent, None)
        .await
        .unwrap()
        .unwrap();
    assert!(reason.contains("service info not found"));
    learn_model_result(&bus, Some(&agent), StopReason::EndTurn, None).await;
    assert!(
        crossagents_orchestrator::approval::unusable_for(store.as_ref(), &agent, None)
            .await
            .unwrap()
            .is_none()
    );
}

struct WindowDriver {
    seen: std::sync::Mutex<Vec<HashMap<String, u64>>>,
}

#[async_trait]
impl Driver for WindowDriver {
    fn name(&self) -> &str {
        "claude"
    }
    fn kind(&self) -> crossagents_core::DriverKind {
        crossagents_core::DriverKind::ClaudeNative
    }
    fn capabilities(&self) -> crossagents_core::Capabilities {
        Default::default()
    }
    fn models(&self) -> Vec<String> {
        Vec::new()
    }
    async fn open(
        &self,
        spec: SessionSpec,
    ) -> Result<Box<dyn crossagents_core::DriverSession>, CoreError> {
        self.seen.lock().unwrap().push(spec.context_windows.clone());
        let _ = spec
            .events
            .send(SessionEvent::from(SessionEventKind::ContextWindow {
                model: "claude-opus-5-5".into(),
                size: 1_000_000,
            }));
        Ok(Box::new(HoldSession {
            entered: std::sync::atomic::AtomicBool::new(false),
            hold: tokio::sync::Notify::new(),
        }))
    }
}

struct WrapWith<D>(Arc<D>);

impl<D: Driver + 'static> crossagents_plugins::DriverWrap for WrapWith<D> {
    fn wrap(
        &self,
        _plugin: &str,
        _kind: crossagents_core::DriverKind,
        _local: Arc<dyn Driver>,
    ) -> Arc<dyn Driver> {
        self.0.clone()
    }
}

struct KnownSetup;

#[async_trait]
impl SessionSetup for KnownSetup {
    async fn prepare(&self, _agent: &Agent) -> Result<SessionExtras, CoreError> {
        Ok(SessionExtras::default())
    }
    async fn context_windows(&self, _agent: &Agent) -> (Option<String>, HashMap<String, u64>) {
        (
            Some("acct".into()),
            HashMap::from([("claude-opus-5-5".to_owned(), 1_000_000)]),
        )
    }
}

#[tokio::test]
async fn a_session_starts_with_the_known_windows_and_the_reported_one_is_filed_by_account() {
    let store = Arc::new(
        crossagents_store_sqlite::SqliteStore::open_in_memory()
            .await
            .unwrap(),
    );
    let driver = Arc::new(WindowDriver {
        seen: Default::default(),
    });
    let runtime = Runtime::new(
        Arc::new(EventBus::new(store.clone())),
        PluginRegistry::with_config(&BTreeMap::new()).with_wrap(Arc::new(WrapWith(driver.clone()))),
    )
    .with_setup(Arc::new(KnownSetup));
    let mut agent = external("wendy");
    agent.plugin = "claude".into();
    agent.model = Some("opus".into());
    // No `config.account`: the account comes from the setup.
    store.insert_agent(&agent).await.unwrap();
    runtime.start(&AgentKey::Id(agent.id)).await.unwrap();

    assert_eq!(
        driver.seen.lock().unwrap().as_slice(),
        [HashMap::from([("claude-opus-5-5".to_owned(), 1_000_000)])]
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let windows = store.context_windows("claude", "acct").await.unwrap();
        if windows.len() == 2 {
            assert_eq!(windows["claude-opus-5-5"], 1_000_000);
            assert_eq!(windows["opus"], 1_000_000);
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "not recorded: {windows:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn delivery(id: MessageId) -> Delivery {
    Delivery::new(id, false, None)
}

/// Past the cap the oldest kept delivery goes, the newest stays, and a repeat of an id
/// still inside the window is still answered with its delivery.
#[test]
fn client_history_drops_the_oldest_and_keeps_repeats() {
    let mut log = ClientLog::default();
    let agent = AgentId::new();
    let ids: Vec<MessageId> = (0..CLIENT_HISTORY + 8).map(|_| MessageId::new()).collect();
    for id in &ids {
        log.settle(agent, *id, Settled::Delivery(&delivery(*id)));
    }
    assert!(log.get(agent, ids[0]).is_none(), "the oldest went");
    assert!(log.get(agent, ids[7]).is_none(), "up to the excess went");
    assert!(log.get(agent, ids[8]).is_some(), "the window starts here");
    assert!(
        matches!(log.get(agent, ids[CLIENT_HISTORY + 7]), Some(ClientEntry::Done(d)) if d.message_id == ids[CLIENT_HISTORY + 7]),
        "the newest is kept"
    );
    // A pending send is not dropped, even while finished ones overflow.
    let pending = MessageId::new();
    log.pending(agent, pending, Arc::new(Notify::new()));
    for _ in 0..8 {
        let id = MessageId::new();
        log.settle(agent, id, Settled::Delivery(&delivery(id)));
    }
    assert!(matches!(
        log.get(agent, pending),
        Some(ClientEntry::Pending(_))
    ));
    // Another agent's history is untouched.
    let other = AgentId::new();
    log.settle(other, ids[0], Settled::Delivery(&delivery(ids[0])));
    assert!(log.get(other, ids[0]).is_some());
    // Forgetting an agent clears just its records.
    log.forget(agent);
    assert!(log.get(agent, pending).is_none());
    assert!(log.get(other, ids[0]).is_some());
}

/// A send whose write timed out is remembered as "may have arrived": a repeat must answer
/// with that, not start over.
#[test]
fn a_timed_out_send_is_answered_unknown_on_a_repeat() {
    let mut log = ClientLog::default();
    let agent = AgentId::new();
    let client = MessageId::new();
    let sent = MessageId::new();
    log.settle(agent, client, Settled::Unknown(sent));
    assert!(
        matches!(log.get(agent, client), Some(ClientEntry::Unknown(id)) if *id == sent),
        "a repeat must not write the message again"
    );
    // A refused send frees the id, so the same one can try again.
    let retried = MessageId::new();
    log.settle(agent, retried, Settled::Nothing);
    assert!(log.get(agent, retried).is_none());
}

fn sample(class: NoticeClass, topic: &str, line: &str, secs: i64) -> PendingNotice {
    let at = Utc::now() + ChronoDuration::seconds(secs);
    PendingNotice {
        agent: AgentId::new(),
        topic: topic.into(),
        line: line.into(),
        class,
        first_at: at,
        updated_at: at,
        carried_by: None,
        wake_tries: 0,
    }
}

#[test]
fn a_wake_lists_actions_before_silent_changes() {
    let rows = vec![
        sample(NoticeClass::Silent, "s", "quiet", 1),
        sample(NoticeClass::Batch, "b", "batched", 2),
        sample(NoticeClass::RunDone, "r", "done", 3),
        sample(NoticeClass::Decide, "d", "choose", 4),
        sample(NoticeClass::Unblock, "u", "unblock", 5),
    ];
    let (text, lines) = compose_notices(&rows);
    let handle = text.find("To handle").unwrap();
    let since = text.find("Since last time").unwrap();
    assert!(handle < since, "{text}");
    assert!(text.find("[unblock]").unwrap() < text.find("[decide]").unwrap());
    assert!(text.find("[decide]").unwrap() < text.find("[run_done]").unwrap());
    assert!(text.find("[run_done]").unwrap() < text.find("[batch]").unwrap());
    assert!(text.find("[batch]").unwrap() < text.find("[silent]").unwrap());
    assert_eq!(
        lines,
        vec![
            "unblock".to_owned(),
            "choose".to_owned(),
            "done".to_owned(),
            "batched".to_owned(),
            "quiet".to_owned(),
        ]
    );
}

fn external(name: &str) -> Agent {
    Agent {
        node: None,
        id: AgentId::new(),
        name: name.into(),
        name_source: NameSource::Chosen,
        plugin: "external".into(),
        driver: None,
        model: None,
        role: crossagents_core::Role::Worker,
        home: PathBuf::from("."),
        cwd: PathBuf::from("."),
        config: serde_json::json!({}),
        status: AgentStatus::Stopped,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        profile: Default::default(),
        topic: None,
        archived_at: None,
    }
}

async fn harness(name: &str) -> (Arc<crossagents_store_sqlite::SqliteStore>, Runtime, Agent) {
    let store = Arc::new(
        crossagents_store_sqlite::SqliteStore::open_in_memory()
            .await
            .unwrap(),
    );
    let runtime = Runtime::new(
        Arc::new(EventBus::new(store.clone())),
        PluginRegistry::default(),
    );
    let agent = external(name);
    store.insert_agent(&agent).await.unwrap();
    (store, runtime, agent)
}

fn notice_texts(events: &[crossagents_core::Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::AgentInput {
                from: Some(MessageSource::Notice),
                text,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_same_topic_replaces_the_line_and_keeps_first_at() {
    let (store, runtime, agent) = harness("gia").await;
    let key = AgentKey::Id(agent.id);
    runtime
        .notify(&key, "task", "older", NoticeClass::Batch)
        .await
        .unwrap();
    let first = store.list_pending_notices(Some(agent.id)).await.unwrap()[0].first_at;
    runtime
        .notify(&key, "task", "newer", NoticeClass::Silent)
        .await
        .unwrap();
    let rows = store.list_pending_notices(Some(agent.id)).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].line, "newer");
    assert_eq!(rows[0].class, NoticeClass::Silent);
    assert_eq!(rows[0].first_at, first);
    runtime.poll_notice_wakes().await.unwrap();
    assert!(
        notice_texts(&store.events_since(0, 20).await.unwrap()).is_empty(),
        "replacing a batch with silent woke"
    );
}

#[tokio::test]
async fn an_archived_agent_is_not_delivered_and_keeps_the_row() {
    let (store, runtime, agent) = harness("lea").await;
    crossagents_store_sqlite::sqlx::query("UPDATE agents SET archived_at = ?1 WHERE id = ?2")
        .bind(Utc::now().to_rfc3339())
        .bind(agent.id.to_string())
        .execute(store.pool())
        .await
        .unwrap();
    runtime
        .notify(&AgentKey::Id(agent.id), "need", "kept", NoticeClass::Decide)
        .await
        .unwrap();
    runtime.poll_notice_wakes().await.unwrap();
    assert!(
        notice_texts(&store.events_since(0, 20).await.unwrap()).is_empty(),
        "an archived agent was woken"
    );
    let rows = store.list_pending_notices(Some(agent.id)).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].line, "kept");
    assert!(rows[0].carried_by.is_none());
    assert_eq!(rows[0].wake_tries, 0);
}

#[tokio::test]
async fn deleting_an_agent_drops_its_pending_notices() {
    let (store, runtime, agent) = harness("moe").await;
    runtime
        .notify(
            &AgentKey::Id(agent.id),
            "progress",
            "kept until delete",
            NoticeClass::Silent,
        )
        .await
        .unwrap();
    store.delete_agent(agent.id).await.unwrap();
    assert!(
        store
            .list_pending_notices(Some(agent.id))
            .await
            .unwrap()
            .is_empty()
    );
}

/// A session whose first prompt does not return until `hold` is notified.
struct HoldSession {
    entered: std::sync::atomic::AtomicBool,
    hold: tokio::sync::Notify,
}

#[async_trait]
impl DriverSession for HoldSession {
    fn session_id(&self) -> &str {
        "held"
    }

    async fn prompt(&self, _text: &str) -> Result<crossagents_core::TurnOutcome, CoreError> {
        self.entered.store(true, Ordering::SeqCst);
        self.hold.notified().await;
        Ok(crossagents_core::TurnOutcome {
            stop_reason: StopReason::EndTurn,
            turn_id: None,
        })
    }

    async fn interrupt(&self) -> Result<(), CoreError> {
        Ok(())
    }

    async fn shutdown(&self) {}
}

/// An in-hub agent whose turn is blocked, so a later message stays waiting.
async fn busy_agent(
    store: &crossagents_store_sqlite::SqliteStore,
    runtime: &Runtime,
    agent: &Agent,
) -> (mpsc::UnboundedSender<SessionEvent>, Arc<HoldSession>) {
    crossagents_store_sqlite::sqlx::query("UPDATE agents SET plugin = 'local' WHERE id = ?1")
        .bind(agent.id.to_string())
        .execute(store.pool())
        .await
        .unwrap();
    let (events_tx, events_rx) = mpsc::unbounded_channel();
    let (control_tx, control_rx) = mpsc::unbounded_channel();
    let session = Arc::new(HoldSession {
        entered: std::sync::atomic::AtomicBool::new(false),
        hold: tokio::sync::Notify::new(),
    });
    let generation = runtime.inner.generation.fetch_add(1, Ordering::Relaxed);
    let inbox = runtime
        .install(
            agent.id,
            session.clone(),
            Channels {
                account: None,
                events: events_rx,
                control_tx,
                control_rx,
                generation,
            },
            None,
            None,
            false,
        )
        .await;
    inbox.push(
        (
            MessageId::new(),
            Prompt {
                text: "busy".into(),
                attachments: Vec::new(),
            },
        ),
        false,
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !session.entered.load(Ordering::SeqCst) {
        if tokio::time::Instant::now() > deadline {
            panic!("the turn did not start");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (events_tx, session)
}

async fn person_carries_a_notice(
    store: &crossagents_store_sqlite::SqliteStore,
    runtime: &Runtime,
    agent: &Agent,
) -> MessageId {
    let now = Utc::now();
    store
        .upsert_pending_notice(&PendingNotice {
            agent: agent.id,
            topic: "need".into(),
            line: "choose".into(),
            class: NoticeClass::Decide,
            first_at: now,
            updated_at: now,
            carried_by: None,
            wake_tries: 0,
        })
        .await
        .unwrap();
    let delivery = runtime
        .send(
            &AgentKey::Id(agent.id),
            "please look".into(),
            MessageSource::Human,
        )
        .await
        .unwrap();
    assert!(delivery.queued, "the person's message started at once");
    let rows = store.list_pending_notices(Some(agent.id)).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].carried_by, Some(delivery.message_id));
    delivery.message_id
}

fn carried_is_free(rows: &[PendingNotice]) {
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].line, "choose");
    assert!(rows[0].carried_by.is_none());
    assert_eq!(rows[0].wake_tries, 1);
}

#[tokio::test]
async fn withdrawing_a_persons_message_releases_the_notices_it_carried() {
    let (store, runtime, agent) = harness("niel").await;
    let (_events, _session) = busy_agent(&store, &runtime, &agent).await;
    let message = person_carries_a_notice(&store, &runtime, &agent).await;
    runtime
        .withdraw(&AgentKey::Id(agent.id), message)
        .await
        .unwrap();
    let rows = store.list_pending_notices(Some(agent.id)).await.unwrap();
    carried_is_free(&rows);
    runtime.poll_notice_wakes().await.unwrap();
    let wakes = notice_texts(&store.events_since(0, 20).await.unwrap());
    assert_eq!(wakes.len(), 1, "{wakes:?}");
    assert!(wakes[0].contains("[decide] choose"), "{}", wakes[0]);
}

#[tokio::test]
async fn a_session_exit_releases_notices_a_waiting_message_carried() {
    let (store, runtime, agent) = harness("orin").await;
    let (events, _session) = busy_agent(&store, &runtime, &agent).await;
    let message = person_carries_a_notice(&store, &runtime, &agent).await;
    events
        .send(
            SessionEventKind::Exited {
                message: "gone".into(),
                cause: None,
                code: None,
            }
            .into(),
        )
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let withdrawn = store
            .events_since(0, 40)
            .await
            .unwrap()
            .iter()
            .any(|event| {
                matches!(
                    &event.kind,
                    EventKind::AgentInputWithdrawn { message_id, .. } if *message_id == message
                )
            });
        if withdrawn {
            break;
        }
        if tokio::time::Instant::now() > deadline {
            panic!("the exit did not take the waiting message back");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let rows = store.list_pending_notices(Some(agent.id)).await.unwrap();
    carried_is_free(&rows);
    // The process is gone. A new session is what the next start would open, so the
    // poll can hand the wake over.
    let (_events, _again) = busy_agent(&store, &runtime, &agent).await;
    runtime.poll_notice_wakes().await.unwrap();
    let wakes = notice_texts(&store.events_since(0, 40).await.unwrap());
    assert_eq!(wakes.len(), 1, "{wakes:?}");
    assert!(wakes[0].contains("[decide] choose"), "{}", wakes[0]);
}

#[tokio::test]
async fn release_stranded_keeps_a_turn_this_hub_takes_over() {
    let (store, _runtime, agent) = harness("keep").await;
    let now = Utc::now();
    let kept = store
        .upsert_pending_notice(&PendingNotice {
            agent: agent.id,
            topic: "kept".into(),
            line: "still running".into(),
            class: NoticeClass::Decide,
            first_at: now,
            updated_at: now,
            carried_by: None,
            wake_tries: 0,
        })
        .await
        .unwrap();
    let dropped = store
        .upsert_pending_notice(&PendingNotice {
            agent: agent.id,
            topic: "dropped".into(),
            line: "left behind".into(),
            class: NoticeClass::Decide,
            first_at: now,
            updated_at: now,
            carried_by: None,
            wake_tries: 0,
        })
        .await
        .unwrap();
    let running = MessageId::new();
    store
        .mark_notices_carried(agent.id, &[("kept".into(), kept.updated_at)], running)
        .await
        .unwrap();
    store
        .mark_notices_carried(
            agent.id,
            &[("dropped".into(), dropped.updated_at)],
            MessageId::new(),
        )
        .await
        .unwrap();
    store.release_stranded_notices(&[running]).await.unwrap();
    let rows = store.list_pending_notices(Some(agent.id)).await.unwrap();
    let kept_row = rows.iter().find(|row| row.topic == "kept").unwrap();
    let dropped_row = rows.iter().find(|row| row.topic == "dropped").unwrap();
    assert_eq!(kept_row.line, "still running");
    assert_eq!(kept_row.carried_by, Some(running));
    assert_eq!(kept_row.wake_tries, 0);
    assert_eq!(dropped_row.line, "left behind");
    assert!(dropped_row.carried_by.is_none());
    assert_eq!(dropped_row.wake_tries, 0);
}

#[tokio::test]
async fn set_model_forwards_effort_clear_and_drops_incompatible_effort() {
    struct RecordingSession {
        calls: std::sync::Mutex<Vec<(Option<String>, Option<String>)>>,
    }

    #[async_trait::async_trait]
    impl DriverSession for RecordingSession {
        fn session_id(&self) -> &str {
            "rec-1"
        }
        async fn prompt(&self, _text: &str) -> Result<crossagents_core::TurnOutcome, CoreError> {
            Ok(crossagents_core::TurnOutcome {
                stop_reason: StopReason::EndTurn,
                turn_id: None,
            })
        }
        async fn interrupt(&self) -> Result<(), CoreError> {
            Ok(())
        }
        async fn set_model(
            &self,
            model: Option<&str>,
            effort: Option<&str>,
        ) -> Result<(), CoreError> {
            self.calls
                .lock()
                .unwrap()
                .push((model.map(str::to_owned), effort.map(str::to_owned)));
            Ok(())
        }
        async fn shutdown(&self) {}
    }

    let store = Arc::new(
        crossagents_store_sqlite::SqliteStore::open_in_memory()
            .await
            .unwrap(),
    );
    let runtime = Runtime::new(
        Arc::new(EventBus::new(store.clone())),
        PluginRegistry::with_config(&Default::default()),
    );
    let agent = Agent {
        node: None,
        id: AgentId::new(),
        name: "Quinn".into(),
        name_source: Default::default(),
        plugin: "antigravity".into(),
        driver: None,
        model: Some("gemini-3.8-flash".into()),
        role: crossagents_core::Role::Worker,
        home: PathBuf::from("."),
        cwd: PathBuf::from("."),
        config: serde_json::json!({ "effort": "medium" }),
        status: AgentStatus::Idle,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        profile: Default::default(),
        topic: None,
        archived_at: None,
    };
    store.insert_agent(&agent).await.unwrap();
    let session = Arc::new(RecordingSession {
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let (control, _rx) = mpsc::unbounded_channel();
    runtime.inner.live.lock().await.insert(
        agent.id,
        Arc::new(Live {
            generation: 1,
            session: session.clone(),
            inbox: Arc::new(Inbox::default()),
            control,
            attachments: None,
            steer: false,
        }),
    );

    // 1. Clearing effort (`Some("")`) removes `config.effort` AND forwards `Some("")` to the live session.
    let cleared = runtime
        .set_model(
            &AgentKey::Id(agent.id),
            Some("gemini-3.8-flash".into()),
            Some(String::new()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(effort_of(&cleared), None);

    // 2. Setting effort on a bare model stores and forwards it.
    let set_bare = runtime
        .set_model(
            &AgentKey::Id(agent.id),
            Some("gemini-3.8-flash".into()),
            Some("medium".into()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(effort_of(&set_bare).as_deref(), Some("medium"));

    // 3. Switching to an effort-suffixed Antigravity model (`gemini-4-neon-xhigh`) drops the
    //    incompatible `config.effort = "medium"` and forwards `Some("")` to clear it live.
    let switched = runtime
        .set_model(
            &AgentKey::Id(agent.id),
            Some("gemini-4-neon-xhigh".into()),
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(switched.model.as_deref(), Some("gemini-4-neon-xhigh"));
    assert_eq!(effort_of(&switched), None);

    // 4. Explicitly passing an incompatible effort on `gemini-4-neon-xhigh` also clears it.
    let conflicted = runtime
        .set_model(
            &AgentKey::Id(agent.id),
            Some("gemini-4-neon-xhigh".into()),
            Some("medium".into()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(effort_of(&conflicted), None);

    let calls = session.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            (Some("gemini-3.8-flash".into()), Some(String::new())),
            (Some("gemini-3.8-flash".into()), Some("medium".into())),
            (Some("gemini-4-neon-xhigh".into()), Some(String::new())),
            (Some("gemini-4-neon-xhigh".into()), Some(String::new())),
        ]
    );
}

#[tokio::test]
async fn set_model_stores_the_speed_and_forwards_it_to_the_live_session() {
    struct SpeedSession {
        speeds: std::sync::Mutex<Vec<Option<String>>>,
    }

    #[async_trait::async_trait]
    impl DriverSession for SpeedSession {
        fn session_id(&self) -> &str {
            "speed-1"
        }
        async fn prompt(&self, _text: &str) -> Result<crossagents_core::TurnOutcome, CoreError> {
            Ok(crossagents_core::TurnOutcome {
                stop_reason: StopReason::EndTurn,
                turn_id: None,
            })
        }
        async fn interrupt(&self) -> Result<(), CoreError> {
            Ok(())
        }
        async fn set_speed(&self, speed: Option<&str>) -> Result<(), CoreError> {
            self.speeds.lock().unwrap().push(speed.map(str::to_owned));
            Ok(())
        }
        async fn shutdown(&self) {}
    }

    let store = Arc::new(
        crossagents_store_sqlite::SqliteStore::open_in_memory()
            .await
            .unwrap(),
    );
    let runtime = Runtime::new(
        Arc::new(EventBus::new(store.clone())),
        PluginRegistry::with_config(&Default::default()),
    );
    let agent = Agent {
        node: None,
        id: AgentId::new(),
        name: "Rae".into(),
        name_source: Default::default(),
        plugin: "codex".into(),
        driver: None,
        model: Some("gpt-6.2-sol".into()),
        role: crossagents_core::Role::Worker,
        home: PathBuf::from("."),
        cwd: PathBuf::from("."),
        config: serde_json::json!({ "effort": "high" }),
        status: AgentStatus::Idle,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        profile: Default::default(),
        topic: None,
        archived_at: None,
    };
    store.insert_agent(&agent).await.unwrap();
    let session = Arc::new(SpeedSession {
        speeds: std::sync::Mutex::new(Vec::new()),
    });
    let (control, _rx) = mpsc::unbounded_channel();
    runtime.inner.live.lock().await.insert(
        agent.id,
        Arc::new(Live {
            generation: 1,
            session: session.clone(),
            inbox: Arc::new(Inbox::default()),
            control,
            attachments: None,
            steer: false,
        }),
    );
    let key = AgentKey::Id(agent.id);
    let speed_of = |agent: &Agent| {
        agent
            .config
            .get("speed")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };

    // Fast is kept in `config.speed` (next to the effort) and goes to the live session.
    let fast = runtime
        .set_model(&key, None, None, Some("priority".into()))
        .await
        .unwrap();
    assert_eq!(speed_of(&fast).as_deref(), Some("priority"));
    assert_eq!(effort_of(&fast).as_deref(), Some("high"));
    // Not naming a speed leaves it alone, and tells the session nothing.
    let same = runtime
        .set_model(&key, None, Some("low".into()), None)
        .await
        .unwrap();
    assert_eq!(speed_of(&same).as_deref(), Some("priority"));
    // The empty speed is the standard one: stored as no key, told as `None`.
    let standard = runtime
        .set_model(&key, None, None, Some(String::new()))
        .await
        .unwrap();
    assert_eq!(speed_of(&standard), None);
    assert_eq!(
        session.speeds.lock().unwrap().clone(),
        vec![Some("priority".to_owned()), None]
    );
}

#[tokio::test]
async fn send_returns_immediately_while_session_open_is_slow() {
    struct GatedDriver {
        release_open: Arc<Notify>,
        open_entered: Arc<Notify>,
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
        open_result: std::sync::Mutex<Option<Result<(), String>>>,
    }

    struct RecordingPromptSession {
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl DriverSession for RecordingPromptSession {
        fn session_id(&self) -> &str {
            "gated-1"
        }
        async fn prompt(&self, text: &str) -> Result<crossagents_core::TurnOutcome, CoreError> {
            self.prompts.lock().unwrap().push(text.to_owned());
            Ok(crossagents_core::TurnOutcome {
                stop_reason: StopReason::EndTurn,
                turn_id: None,
            })
        }
        async fn interrupt(&self) -> Result<(), CoreError> {
            Ok(())
        }
        async fn shutdown(&self) {}
    }

    #[async_trait]
    impl Driver for GatedDriver {
        fn name(&self) -> &str {
            "claude"
        }
        fn kind(&self) -> crossagents_core::DriverKind {
            crossagents_core::DriverKind::ClaudeNative
        }
        fn capabilities(&self) -> crossagents_core::Capabilities {
            Default::default()
        }
        fn models(&self) -> Vec<String> {
            Vec::new()
        }
        async fn open(&self, _spec: SessionSpec) -> Result<Box<dyn DriverSession>, CoreError> {
            self.open_entered.notify_one();
            self.release_open.notified().await;
            if let Some(Err(msg)) = self.open_result.lock().unwrap().take() {
                return Err(CoreError::Agent(msg));
            }
            Ok(Box::new(RecordingPromptSession {
                prompts: self.prompts.clone(),
            }))
        }
    }

    let store = Arc::new(
        crossagents_store_sqlite::SqliteStore::open_in_memory()
            .await
            .unwrap(),
    );
    let release_open = Arc::new(Notify::new());
    let open_entered = Arc::new(Notify::new());
    let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
    let driver = Arc::new(GatedDriver {
        release_open: release_open.clone(),
        open_entered: open_entered.clone(),
        prompts: prompts.clone(),
        open_result: std::sync::Mutex::new(Some(Ok(()))),
    });
    let runtime = Runtime::new(
        Arc::new(EventBus::new(store.clone())),
        PluginRegistry::with_config(&BTreeMap::new()).with_wrap(Arc::new(WrapWith(driver))),
    );
    let mut agent = external("slow-start");
    agent.plugin = "claude".into();
    store.insert_agent(&agent).await.unwrap();
    let key = AgentKey::Id(agent.id);

    // First send returns immediately even though `open()` blocks on `release_open`.
    let d1 = tokio::time::timeout(
        Duration::from_millis(250),
        runtime.send(&key, "first".into(), MessageSource::Human),
    )
    .await
    .expect("send must not block on slow open()")
    .unwrap();
    assert!(!d1.queued);
    assert!(!runtime.is_live(agent.id).await);

    // Wait until background `open()` has actually started and is blocked.
    tokio::time::timeout(Duration::from_millis(500), open_entered.notified())
        .await
        .expect("background ensure_started entered open()");

    let current = store.get_agent(&key).await.unwrap();
    assert_eq!(current.status, AgentStatus::Starting);
    assert_eq!(
        runtime.delivery_state(&current).await,
        DeliveryStatus {
            state: DeliveryState::Starting,
            queued: 1,
        }
    );

    // Rapid follow-up messages enqueue in exact order and `send_now` jumps to the front.
    let d2 = tokio::time::timeout(
        Duration::from_millis(250),
        runtime.send(&key, "second".into(), MessageSource::Human),
    )
    .await
    .expect("second send must not block")
    .unwrap();
    assert!(d2.queued);

    let d_now = tokio::time::timeout(
        Duration::from_millis(250),
        runtime.send_now(&key, "urgent".into(), MessageSource::Human),
    )
    .await
    .expect("send_now must not block")
    .unwrap();
    assert!(d_now.queued);

    assert_eq!(
        runtime.delivery_state(&current).await,
        DeliveryStatus {
            state: DeliveryState::Starting,
            queued: 3,
        }
    );

    // All inputs are already persisted in the event log before `open()` completes.
    let input_count = store
        .events_since(0, 50)
        .await
        .unwrap()
        .iter()
        .filter(|e| matches!(e.kind, EventKind::AgentInput { .. }))
        .count();
    assert_eq!(input_count, 3);

    // Unblock `open()` and confirm all queued prompts execute in exact order.
    release_open.notify_one();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if prompts.lock().unwrap().len() == 3
            && store.get_agent(&key).await.unwrap().status == AgentStatus::Idle
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "queued prompts did not finish: {:?}",
            *prompts.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert_eq!(
        prompts.lock().unwrap().as_slice(),
        ["urgent", "first", "second"]
    );
    assert_eq!(
        runtime
            .delivery_state(&store.get_agent(&key).await.unwrap())
            .await,
        DeliveryStatus {
            state: DeliveryState::Idle,
            queued: 0,
        }
    );
}

#[tokio::test]
async fn send_startup_failure_publishes_error_and_withdraws_pending_messages() {
    struct FailingSetup {
        release: Arc<Notify>,
    }

    #[async_trait]
    impl SessionSetup for FailingSetup {
        async fn prepare(&self, _agent: &Agent) -> Result<SessionExtras, CoreError> {
            self.release.notified().await;
            Err(CoreError::Agent("driver prepare failed".into()))
        }
    }

    let store = Arc::new(
        crossagents_store_sqlite::SqliteStore::open_in_memory()
            .await
            .unwrap(),
    );
    let release = Arc::new(Notify::new());
    let runtime = Runtime::new(
        Arc::new(EventBus::new(store.clone())),
        PluginRegistry::with_config(&BTreeMap::new()),
    )
    .with_setup(Arc::new(FailingSetup {
        release: release.clone(),
    }));
    let mut agent = external("broken");
    agent.plugin = "claude".into();
    store.insert_agent(&agent).await.unwrap();
    let key = AgentKey::Id(agent.id);

    let d1 = runtime
        .send(&key, "one".into(), MessageSource::Human)
        .await
        .unwrap();
    let d2 = runtime
        .send(&key, "two".into(), MessageSource::Human)
        .await
        .unwrap();
    assert!(!d1.queued);
    assert!(d2.queued);

    // Let `prepare()` fail in the background.
    tokio::task::yield_now().await;
    release.notify_one();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let current = store.get_agent(&key).await.unwrap();
        let events = store.events_since(0, 50).await.unwrap();
        let withdrawn: Vec<MessageId> = events
            .iter()
            .filter_map(|e| match e.kind {
                EventKind::AgentInputWithdrawn { message_id, .. } => Some(message_id),
                _ => None,
            })
            .collect();
        let has_error = events.iter().any(|e| {
            matches!(&e.kind, EventKind::AgentError { message, .. } if message.contains("driver prepare failed"))
        });
        if current.status == AgentStatus::Error
            && has_error
            && withdrawn.contains(&d1.message_id)
            && withdrawn.contains(&d2.message_id)
            && runtime.delivery_state(&current).await
                == (DeliveryStatus {
                    state: DeliveryState::Idle,
                    queued: 0,
                })
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "startup failure did not settle cleanly: status={:?} withdrawn={withdrawn:?} has_error={has_error}",
            current.status
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}
