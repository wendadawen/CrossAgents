//! Event bus: persist, then broadcast, then notify sinks.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::{Mutex, broadcast};

use crate::error::CoreError;
use crate::event::{Event, EventKind, EventSink};
use crate::store::Store;

const CHANNEL_CAPACITY: usize = 4096;

/// How many live event streams are open. The hub's own sinks are not streams, so this is the
/// GUI (and a `crossagents events` tail): the browser tools answer at once that a window is
/// needed when it is zero, instead of waiting for a viewer that is not there.
#[derive(Debug, Default)]
pub struct Viewers {
    open: AtomicUsize,
}

impl Viewers {
    /// Counts one stream until the guard is dropped.
    pub fn attach(self: &Arc<Self>) -> ViewerGuard {
        self.open.fetch_add(1, Ordering::SeqCst);
        ViewerGuard(self.clone())
    }

    pub fn count(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }
}

/// One open stream; dropping it (the client went away) stops counting it.
pub struct ViewerGuard(Arc<Viewers>);

impl Drop for ViewerGuard {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct EventBus {
    store: Arc<dyn Store>,
    tx: broadcast::Sender<Event>,
    sinks: Vec<Arc<dyn EventSink>>,
    /// Serializes event appends so sequence numbers are assigned without contention.
    publish_lock: Mutex<()>,
}

impl EventBus {
    pub fn new(store: Arc<dyn Store>) -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self {
            store,
            tx,
            sinks: Vec::new(),
            publish_lock: Mutex::new(()),
        }
    }

    pub fn with_sink(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.sinks.push(sink);
        self
    }

    pub fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }

    pub async fn publish(&self, kind: EventKind) -> Result<Event, CoreError> {
        let event = {
            let _guard = self.publish_lock.lock().await;
            let event = self.store.append_event(kind).await?;
            // Broadcast under the same lock so subscribers strictly observe monotonic seq order;
            // sinks run after release so re-entrant publishes cannot deadlock.
            let _ = self.tx.send(event.clone());
            event
        };
        for sink in &self.sinks {
            sink.handle(&event).await;
        }
        Ok(event)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;
    use crate::event::EVENT_SCHEMA_VERSION;
    use crate::ids::{AgentId, RunId, TaskId};
    use crate::model::{Agent, AgentStatus, Run, Task};

    #[derive(Default)]
    struct MemStore {
        events: StdMutex<Vec<Event>>,
    }

    #[async_trait]
    impl Store for MemStore {
        async fn insert_agent(&self, _: &Agent) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
        async fn get_agent(&self, _: AgentId) -> Result<Agent, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn list_agents(&self) -> Result<Vec<Agent>, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn conversation_activity(&self) -> Result<std::collections::HashMap<AgentId, chrono::DateTime<Utc>>, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn delete_agent(&self, _: AgentId) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
        async fn update_agent_status(&self, _: AgentId, _: AgentStatus) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
        async fn append_event(&self, kind: EventKind) -> Result<Event, CoreError> {
            tokio::task::yield_now().await;
            let mut events = self.events.lock().unwrap();
            let event = Event {
                seq: events.len() as u64 + 1,
                id: Uuid::now_v7(),
                ts: Utc::now(),
                schema: EVENT_SCHEMA_VERSION,
                kind,
            };
            events.push(event.clone());
            Ok(event)
        }
        async fn events_since(&self, after: u64, _: u32) -> Result<Vec<Event>, CoreError> {
            let events = self.events.lock().unwrap();
            Ok(events.iter().filter(|e| e.seq > after).cloned().collect())
        }
        async fn latest_event_seq(&self) -> Result<u64, CoreError> {
            Ok(self.events.lock().unwrap().len() as u64)
        }
        async fn insert_run(&self, _: &Run) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
        async fn get_run(&self, _: RunId) -> Result<Run, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn list_runs(&self) -> Result<Vec<Run>, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn update_run(&self, _: &Run) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
        async fn insert_task(&self, _: &Task) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
        async fn get_task(&self, _: TaskId) -> Result<Task, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn list_tasks(&self, _: RunId) -> Result<Vec<Task>, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn update_task(&self, _: &Task) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
        async fn insert_account(&self, _: &crate::Account) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
        async fn get_account(&self, _: &str) -> Result<crate::Account, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn list_accounts(&self) -> Result<Vec<crate::Account>, CoreError> {
            unreachable!("unused in bus test")
        }
        async fn delete_account(&self, _: &str) -> Result<(), CoreError> {
            unreachable!("unused in bus test")
        }
    }

    #[derive(Default)]
    struct CountingSink(AtomicUsize);

    #[async_trait]
    impl EventSink for CountingSink {
        async fn handle(&self, _: &Event) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn publish_persists_broadcasts_and_notifies() {
        let store = Arc::new(MemStore::default());
        let sink = Arc::new(CountingSink::default());
        let bus = EventBus::new(store.clone()).with_sink(sink.clone());
        let mut rx = bus.subscribe();

        let first = bus
            .publish(EventKind::HubStarted {
                version: "0".into(),
            })
            .await
            .unwrap();
        let second = bus.publish(EventKind::HubStopping).await.unwrap();

        assert_eq!((first.seq, second.seq), (1, 2));
        assert_eq!(store.events_since(0, 10).await.unwrap().len(), 2);
        assert_eq!(rx.recv().await.unwrap(), first);
        assert_eq!(rx.recv().await.unwrap(), second);
        assert_eq!(sink.0.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn concurrent_publish_broadcasts_strictly_in_seq_order() {
        let store = Arc::new(MemStore::default());
        let bus = Arc::new(EventBus::new(store));
        let mut rx = bus.subscribe();
        let count = 2000usize;
        let reader = tokio::spawn(async move {
            for expected in 1..=(count as u64) {
                let ev = rx.recv().await.unwrap();
                assert_eq!(
                    ev.seq, expected,
                    "EventBus broadcast out of order: expected seq {expected}, got {}",
                    ev.seq
                );
            }
        });
        let mut handles = Vec::with_capacity(count);
        for i in 0..count {
            let bus = Arc::clone(&bus);
            handles.push(tokio::spawn(async move {
                bus.publish(EventKind::HubStarted {
                    version: format!("v{i}"),
                })
                .await
                .unwrap()
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        reader.await.unwrap();
    }
}
