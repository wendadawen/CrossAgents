use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentStatus, CoreError, DeliveryState, DeliveryStatus, Driver, DriverSession,
    EventBus, EventKind, MessageId, MessageSource, NoticeClass, SessionSpec, StopReason, Store,
};
use crossagents_plugins::PluginRegistry;
use tokio::sync::{Notify, mpsc};

use super::external;
use crate::runtime::Runtime;
use crate::runtime::controls::effort_of;
use crate::runtime::inbox::Inbox;
use crate::runtime::lifecycle::{Live, SessionExtras, SessionSetup};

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
        id: AgentId::new(),
        name: "Quinn".into(),
        name_source: Default::default(),
        plugin: "antigravity".into(),
        driver: None,
        model: Some("gemini-3.8-flash".into()),
        home: PathBuf::from("."),
        cwd: PathBuf::from("."),
        config: serde_json::json!({ "effort": "medium" }),
        status: AgentStatus::Idle,
        created_at: Utc::now(),
        updated_at: Utc::now(),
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
            credential: None,
            session: session.clone(),
            permissions: None,
            inbox: Arc::new(Inbox::default()),
            control,
            attachments: None,
            steer: false,
        }),
    );

    // 1. Clearing effort (`Some("")`) removes `config.effort` AND forwards `Some("")` to the live session.
    let cleared = runtime
        .set_model(
            agent.id,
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
            agent.id,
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
        .set_model(agent.id, Some("gemini-4-neon-xhigh".into()), None, None)
        .await
        .unwrap();
    assert_eq!(switched.model.as_deref(), Some("gemini-4-neon-xhigh"));
    assert_eq!(effort_of(&switched), None);

    // 4. Explicitly passing an incompatible effort on `gemini-4-neon-xhigh` also clears it.
    let conflicted = runtime
        .set_model(
            agent.id,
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
        id: AgentId::new(),
        name: "Rae".into(),
        name_source: Default::default(),
        plugin: "codex".into(),
        driver: None,
        model: Some("gpt-6.2-sol".into()),
        home: PathBuf::from("."),
        cwd: PathBuf::from("."),
        config: serde_json::json!({ "effort": "high" }),
        status: AgentStatus::Idle,
        created_at: Utc::now(),
        updated_at: Utc::now(),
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
            credential: None,
            session: session.clone(),
            permissions: None,
            inbox: Arc::new(Inbox::default()),
            control,
            attachments: None,
            steer: false,
        }),
    );
    let speed_of = |agent: &Agent| {
        agent
            .config
            .get("speed")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };

    // Fast is kept in `config.speed` (next to the effort) and goes to the live session.
    let fast = runtime
        .set_model(agent.id, None, None, Some("priority".into()))
        .await
        .unwrap();
    assert_eq!(speed_of(&fast).as_deref(), Some("priority"));
    assert_eq!(effort_of(&fast).as_deref(), Some("high"));
    // Not naming a speed leaves it alone, and tells the session nothing.
    let same = runtime
        .set_model(agent.id, None, Some("low".into()), None)
        .await
        .unwrap();
    assert_eq!(speed_of(&same).as_deref(), Some("priority"));
    // The empty speed is the standard one: stored as no key, told as `None`.
    let standard = runtime
        .set_model(agent.id, None, None, Some(String::new()))
        .await
        .unwrap();
    assert_eq!(speed_of(&standard), None);
    assert_eq!(
        session.speeds.lock().unwrap().clone(),
        vec![Some("priority".to_owned()), None]
    );
}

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

#[tokio::test]
async fn send_returns_immediately_while_session_open_is_slow() {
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
        PluginRegistry::with_config(&BTreeMap::new()),
    )
    .with_test_driver(driver);
    let mut agent = external("slow-start");
    agent.plugin = "claude".into();
    store.insert_agent(&agent).await.unwrap();
    let key = agent.id;

    // First send returns immediately even though `open()` blocks on `release_open`.
    let d1 = tokio::time::timeout(
        Duration::from_millis(250),
        runtime.send(agent.id, "first".into(), MessageSource::Human),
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

    let current = store.get_agent(key).await.unwrap();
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
        runtime.send(agent.id, "second".into(), MessageSource::Human),
    )
    .await
    .expect("second send must not block")
    .unwrap();
    assert!(d2.queued);

    let d_now = tokio::time::timeout(
        Duration::from_millis(250),
        runtime.send_now(agent.id, "urgent".into(), MessageSource::Human),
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
            && store.get_agent(key).await.unwrap().status == AgentStatus::Idle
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
            .delivery_state(&store.get_agent(key).await.unwrap())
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
    }))
    .unwrap();
    let mut agent = external("broken");
    agent.plugin = "claude".into();
    store.insert_agent(&agent).await.unwrap();
    let key = agent.id;

    let d1 = runtime
        .send(agent.id, "one".into(), MessageSource::Human)
        .await
        .unwrap();
    let d2 = runtime
        .send(agent.id, "two".into(), MessageSource::Human)
        .await
        .unwrap();
    assert!(!d1.queued);
    assert!(d2.queued);

    // Let `prepare()` fail in the background.
    tokio::task::yield_now().await;
    release.notify_one();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let current = store.get_agent(key).await.unwrap();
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

#[tokio::test]
async fn carried_notice_wake_is_not_marked_stale_while_open_is_in_flight() {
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
        PluginRegistry::with_config(&BTreeMap::new()),
    )
    .with_test_driver(driver);
    let mut agent = external("slow-wake");
    agent.plugin = "claude".into();
    store.insert_agent(&agent).await.unwrap();
    let key = agent.id;

    // Immediate notice queues a wake into `carried` and starts `open()` in the background.
    runtime
        .notify(key, "need", "decide first", NoticeClass::Decide)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_millis(500), open_entered.notified())
        .await
        .expect("background ensure_started entered open()");

    assert!(
        runtime.has_waiting_digest(key).await,
        "carried wake must still count as waiting while open() is running"
    );

    // A notice-loop tick must not withdraw/re-queue the carried wake or bump wake_tries.
    runtime.poll_notice_wakes().await.unwrap();
    runtime
        .notify(key, "note", "update while starting", NoticeClass::Batch)
        .await
        .unwrap();

    let events = store.events_since(0, 50).await.unwrap();
    let inputs = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::AgentInput { .. }))
        .count();
    let withdrawn = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::AgentInputWithdrawn { .. }))
        .count();
    let updated = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::AgentInputUpdated { .. }))
        .count();
    assert_eq!(inputs, 1, "must not queue duplicate wake while open() runs");
    assert_eq!(withdrawn, 0, "must not withdraw carried wake as stale");
    assert_eq!(updated, 1, "new notice must amend the carried wake in place");
    let rows = store.list_pending_notices(Some(key)).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.wake_tries == 0));

    // Unblocking `open()` executes the single updated wake prompt once.
    release_open.notify_one();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if prompts.lock().unwrap().len() == 1
            && store.get_agent(key).await.unwrap().status == AgentStatus::Idle
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "carried wake did not finish: {:?}",
            *prompts.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let prompt = &prompts.lock().unwrap()[0];
    assert!(prompt.contains("decide first"));
    assert!(prompt.contains("update while starting"));
}

#[tokio::test]
async fn a_pending_steer_ack_pins_the_driver_prompt_and_keeps_its_parent() {
    use crate::runtime::Channels;
    use crate::runtime::inbox::SteerFailure;
    use crossagents_core::{Envelope, Prompt, SessionEvent, SessionEventKind, TurnOutcome};

    struct Session {
        events: mpsc::UnboundedSender<SessionEvent>,
        entered: Notify,
        finish: Notify,
        returned: Notify,
        ack: Notify,
    }
    #[async_trait]
    impl DriverSession for Session {
        fn session_id(&self) -> &str {
            "delayed-steer"
        }
        async fn prompt(&self, text: &str) -> Result<TurnOutcome, CoreError> {
            if text == "first" {
                self.entered.notify_one();
                self.finish.notified().await;
                self.returned.notify_one();
            }
            Ok(TurnOutcome {
                stop_reason: StopReason::EndTurn,
                turn_id: None,
            })
        }
        async fn steer(&self, message_id: MessageId, prompt: &Prompt) -> Result<(), CoreError> {
            if prompt.text == "unknown" {
                return Err(CoreError::OutcomeUnknown("no acknowledgement".into()));
            }
            self.events
                .send(SessionEventKind::SteerRead { message_id }.into())
                .unwrap();
            self.ack.notified().await;
            Ok(())
        }
        async fn interrupt(&self) -> Result<(), CoreError> {
            Ok(())
        }
        async fn shutdown(&self) {}
    }

    let (store, runtime, agent) = super::harness_hosted("delayed-steer").await;
    let (events, events_rx) = mpsc::unbounded_channel();
    let (control_tx, control_rx) = mpsc::unbounded_channel();
    let session = Arc::new(Session {
        events,
        entered: Notify::new(),
        finish: Notify::new(),
        returned: Notify::new(),
        ack: Notify::new(),
    });
    let generation = 1;
    runtime
        .install(
            agent.id,
            session.clone(),
            Channels {
                account: None,
                events: events_rx,
                control_tx,
                control_rx,
                generation,
                credential: None,
                worker_permission: None,
                permissions: None,
                tool_evidence: crate::runtime::tool_evidence::ToolEvidence::open(
                    &runtime.inner.bus,
                    agent.id,
                    crate::runtime::tool_evidence::SessionOrigin::Opened,
                )
                .await
                .unwrap(),
            },
            None,
            crate::runtime::tool_evidence::SessionOrigin::Opened,
            true,
        )
        .await
        .unwrap();
    let mut observed = runtime.inner.bus.subscribe();
    let first = runtime
        .send(agent.id, "first".into(), MessageSource::Human)
        .await
        .unwrap()
        .message_id;
    tokio::time::timeout(Duration::from_secs(2), session.entered.notified())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while !matches!(observed.recv().await.unwrap().kind, EventKind::AgentDeliveryChanged { delivery, .. }
            if delivery.state == DeliveryState::Turn) {}
    }).await.unwrap();
    let unknown = Envelope::new(MessageSource::Notice, "unknown".into());
    let unknown_id = unknown.id;
    assert!(
        matches!(runtime.steer_stream_rules(agent.id, generation, unknown).await,
        Err(SteerFailure::Unknown { message_id, .. }) if message_id == unknown_id)
    );
    let second = runtime
        .send(agent.id, "second".into(), MessageSource::Human)
        .await
        .unwrap()
        .message_id;
    let envelope = Envelope::new(MessageSource::Human, "steer".into());
    let message = envelope.id;
    let delivery = tokio::spawn({
        let runtime = runtime.clone_handle();
        async move {
            runtime
                .steer_envelope_from(agent.id, envelope, None)
                .await
                .unwrap()
        }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while !matches!(observed.recv().await.unwrap().kind, EventKind::AgentSteerRead { message_id, .. }
            if message_id == message) {}
    }).await.unwrap();
    session.finish.notify_one();
    tokio::time::timeout(Duration::from_secs(2), session.returned.notified())
        .await
        .unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(100), async {
        while !matches!(observed.recv().await.unwrap().kind, EventKind::AgentTurnCompleted { message_id, .. }
            if message_id == first) {}
    }).await.is_err(), "completion must wait for the pending steer acknowledgement");
    session.ack.notify_one();
    let ack = tokio::time::timeout(Duration::from_secs(2), delivery)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ack.parent_message_id, Some(first));
    tokio::time::timeout(Duration::from_secs(2), async {
        while !matches!(observed.recv().await.unwrap().kind, EventKind::AgentTurnCompleted { message_id, .. }
            if message_id == second) {}
    }).await.unwrap();
    let events = store.events_since(0, 100).await.unwrap();
    let seq =
        |pred: &dyn Fn(&EventKind) -> bool| events.iter().find(|e| pred(&e.kind)).unwrap().seq;
    let read = seq(
        &|kind| matches!(kind, EventKind::AgentSteerRead { message_id, .. } if *message_id == message),
    );
    let accepted = seq(&|kind| {
        matches!(kind, EventKind::AgentSteered {
        message_id, parent_message_id: Some(parent), ..
    } if *message_id == message && *parent == first)
    });
    let completed = seq(
        &|kind| matches!(kind, EventKind::AgentTurnCompleted { message_id, .. } if *message_id == first),
    );
    let started = seq(
        &|kind| matches!(kind, EventKind::AgentTurnStarted { message_id, .. } if *message_id == second),
    );
    assert!(read < accepted && accepted < completed && completed < started);
    assert!(
        events
            .iter()
            .any(|e| matches!(e.kind, EventKind::AgentInputRefused {
        message_id, reason: crossagents_core::QueuedReason::OutcomeUnknown, ..
    } if message_id == unknown_id))
    );
    assert!(!events.iter().any(|e| matches!(e.kind,
        EventKind::AgentInput { message_id, .. } | EventKind::AgentTurnStarted { message_id, .. }
        if message_id == unknown_id || message_id == message)));
}
