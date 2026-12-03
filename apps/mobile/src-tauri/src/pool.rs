use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use futures_util::future::join_all;
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};

use crate::dial::{NativeSession, json_err};

pub(crate) trait PoolSession: Send + Sync + 'static {
    fn id(&self) -> u64;
    fn slot_key(&self) -> &str;
    fn close(&self) -> impl Future<Output = ()> + Send;
}

impl PoolSession for NativeSession {
    fn id(&self) -> u64 {
        self.id()
    }
    fn slot_key(&self) -> &str {
        self.slot_key()
    }
    async fn close(&self) {
        NativeSession::close(self).await;
    }
}

struct SseEntry {
    session_id: u64,
    cancel: oneshot::Sender<()>,
}

pub(crate) struct PoolCleanupHandle<S = NativeSession> {
    sessions: Arc<AsyncMutex<HashMap<u64, Arc<S>>>>,
    sse: Arc<StdMutex<HashMap<u64, SseEntry>>>,
}

impl<S> Clone for PoolCleanupHandle<S> {
    fn clone(&self) -> Self {
        Self {
            sessions: Arc::clone(&self.sessions),
            sse: Arc::clone(&self.sse),
        }
    }
}

impl<S> PoolCleanupHandle<S> {
    pub(crate) async fn remove_session(&self, session_id: u64) -> Option<Arc<S>> {
        remove_session_from(&self.sessions, &self.sse, session_id).await
    }

    pub(crate) fn remove_sse(&self, id: u64) {
        self.sse.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    }
}

pub(crate) struct LinkPool<S = NativeSession> {
    sessions: Arc<AsyncMutex<HashMap<u64, Arc<S>>>>,
    sse: Arc<StdMutex<HashMap<u64, SseEntry>>>,
    dial_cancels: StdMutex<HashMap<String, (u64, watch::Sender<bool>)>>,
    next_session_id: AtomicU64,
    next_sse_id: AtomicU64,
}

impl<S> Default for LinkPool<S> {
    fn default() -> Self {
        Self {
            sessions: Arc::new(AsyncMutex::new(HashMap::new())),
            sse: Arc::new(StdMutex::new(HashMap::new())),
            dial_cancels: StdMutex::new(HashMap::new()),
            next_session_id: AtomicU64::new(0),
            next_sse_id: AtomicU64::new(0),
        }
    }
}

impl<S: PoolSession> LinkPool<S> {
    pub(crate) fn next_session_id(&self) -> u64 {
        self.next_session_id.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn cleanup_handle(&self) -> PoolCleanupHandle<S> {
        PoolCleanupHandle {
            sessions: Arc::clone(&self.sessions),
            sse: Arc::clone(&self.sse),
        }
    }

    /// Registers an in-flight dial for `slot_key`, cancelling ONLY a prior dial for the same slot.
    pub(crate) fn register_dial(&self, slot_key: &str, session_id: u64) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        let prev = {
            let mut guard = self.dial_cancels.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(slot_key.to_owned(), (session_id, tx))
        };
        if let Some((_, prev_tx)) = prev {
            let _ = prev_tx.send(true);
        }
        rx
    }

    /// Removes our in-flight dial entry; returns `false` if superseded or cleared.
    pub(crate) fn finish_dial(&self, slot_key: &str, session_id: u64) -> bool {
        let mut guard = self.dial_cancels.lock().unwrap_or_else(|e| e.into_inner());
        if guard.get(slot_key).is_some_and(|(id, _)| *id == session_id) {
            guard.remove(slot_key);
            true
        } else {
            false
        }
    }

    /// Atomically checks `finish_dial` and inserts `session`, replacing only same-slot sessions.
    pub(crate) async fn commit_session(
        &self,
        slot_key: &str,
        session: Arc<S>,
    ) -> Result<Vec<Arc<S>>, Arc<S>> {
        let replaced = {
            let mut guard = self.sessions.lock().await;
            if !self.finish_dial(slot_key, session.id()) {
                return Err(session);
            }
            replace_slot_sessions(&mut guard, slot_key, session)
        };
        for old in &replaced {
            self.cancel_sse_for_session(old.id());
        }
        Ok(replaced)
    }

    /// Replaces and returns ONLY prior sessions for `slot_key`, cancelling ONLY their SSEs.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn insert_session(&self, slot_key: &str, session: Arc<S>) -> Vec<Arc<S>> {
        let replaced = {
            let mut guard = self.sessions.lock().await;
            replace_slot_sessions(&mut guard, slot_key, session)
        };
        for old in &replaced {
            self.cancel_sse_for_session(old.id());
        }
        replaced
    }

    /// Strict session lookup: by `session_id`, or single-session fallback when `None`.
    pub(crate) async fn resolve_session(&self, session_id: Option<u64>) -> Result<Arc<S>, String> {
        let guard = self.sessions.lock().await;
        match session_id {
            Some(id) => guard
                .get(&id)
                .cloned()
                .ok_or_else(|| json_err("disconnected", "与 Hub 的连接已断开，请重新连接")),
            None => {
                if guard.len() == 1
                    && let Some(only) = guard.values().next()
                {
                    return Ok(Arc::clone(only));
                }
                if guard.is_empty() {
                    Err(json_err("disconnected", "尚未建立到 Hub 的连接"))
                } else {
                    Err(json_err(
                        "bad_config",
                        "存在多个 Hub 连接，必须指定 sessionId",
                    ))
                }
            }
        }
    }

    pub(crate) async fn register_sse(
        &self,
        session_id: u64,
    ) -> Result<(u64, oneshot::Receiver<()>), String> {
        // Hold the sessions lock through registration so disconnect/replacement cannot miss
        // a late subscription whose HTTP handshake completed against a retired session.
        let sessions = self.sessions.lock().await;
        if !sessions.contains_key(&session_id) {
            return Err(json_err("disconnected", "实时连接所属会话已断开"));
        }
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let id = self.next_sse_id.fetch_add(1, Ordering::Relaxed) + 1;
        self.sse.lock().unwrap_or_else(|e| e.into_inner()).insert(
            id,
            SseEntry {
                session_id,
                cancel: cancel_tx,
            },
        );
        Ok((id, cancel_rx))
    }

    pub(crate) fn unsubscribe_sse(&self, id: u64) {
        let removed = self.sse.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        if let Some(entry) = removed {
            let _ = entry.cancel.send(());
        }
    }

    pub(crate) fn cancel_sse_for_session(&self, session_id: u64) {
        cancel_sse_for_session_map(&self.sse, session_id);
    }

    pub(crate) async fn remove_session(&self, session_id: u64) -> Option<Arc<S>> {
        remove_session_from(&self.sessions, &self.sse, session_id).await
    }

    /// Cancels all in-flight dials, cancels all SSE streams, and drains/closes all sessions.
    pub(crate) async fn disconnect_all(&self) {
        let (dial_txs, drained, sse_txs) = {
            let mut sessions_guard = self.sessions.lock().await;
            let dial_txs: Vec<_> = {
                let mut dial_guard = self.dial_cancels.lock().unwrap_or_else(|e| e.into_inner());
                dial_guard.drain().map(|(_, (_, tx))| tx).collect()
            };
            let drained: Vec<_> = sessions_guard.drain().map(|(_, s)| s).collect();
            let sse_txs: Vec<_> = {
                let mut sse_guard = self.sse.lock().unwrap_or_else(|e| e.into_inner());
                sse_guard.drain().map(|(_, entry)| entry.cancel).collect()
            };
            (dial_txs, drained, sse_txs)
        };
        for tx in dial_txs {
            let _ = tx.send(true);
        }
        for tx in sse_txs {
            let _ = tx.send(());
        }
        join_all(drained.iter().map(|session| session.close())).await;
    }
}

fn replace_slot_sessions<S: PoolSession>(
    map: &mut HashMap<u64, Arc<S>>,
    slot_key: &str,
    session: Arc<S>,
) -> Vec<Arc<S>> {
    let new_id = session.id();
    let old_ids: Vec<u64> = map
        .iter()
        .filter_map(|(&id, existing)| {
            (id != new_id && existing.slot_key() == slot_key).then_some(id)
        })
        .collect();
    let replaced = old_ids.into_iter().filter_map(|id| map.remove(&id)).collect();
    map.insert(new_id, session);
    replaced
}

fn cancel_sse_for_session_map(sse: &StdMutex<HashMap<u64, SseEntry>>, session_id: u64) {
    let senders: Vec<_> = {
        let mut guard = sse.lock().unwrap_or_else(|e| e.into_inner());
        let doomed: Vec<u64> = guard
            .iter()
            .filter_map(|(&id, entry)| (entry.session_id == session_id).then_some(id))
            .collect();
        doomed
            .into_iter()
            .filter_map(|id| guard.remove(&id).map(|entry| entry.cancel))
            .collect()
    };
    for tx in senders {
        let _ = tx.send(());
    }
}

async fn remove_session_from<S>(
    sessions: &AsyncMutex<HashMap<u64, Arc<S>>>,
    sse: &StdMutex<HashMap<u64, SseEntry>>,
    session_id: u64,
) -> Option<Arc<S>> {
    let removed = sessions.lock().await.remove(&session_id);
    cancel_sse_for_session_map(sse, session_id);
    removed
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    #[derive(Debug)]
    struct FakeSession {
        id: u64,
        slot_key: String,
        closed: AtomicBool,
    }

    impl FakeSession {
        fn new(id: u64, slot_key: &str) -> Arc<Self> {
            Arc::new(Self {
                id,
                slot_key: slot_key.to_owned(),
                closed: AtomicBool::new(false),
            })
        }
        fn was_closed(&self) -> bool {
            self.closed.load(Ordering::Acquire)
        }
    }

    impl PoolSession for FakeSession {
        fn id(&self) -> u64 {
            self.id
        }
        fn slot_key(&self) -> &str {
            &self.slot_key
        }
        async fn close(&self) {
            self.closed.store(true, Ordering::Release);
        }
    }

    fn is_pending(rx: &mut oneshot::Receiver<()>) -> bool {
        matches!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty))
    }

    #[test]
    fn concurrent_dials_for_different_hosts_never_cancel_each_other() {
        let pool = LinkPool::<FakeSession>::default();
        let (id_a, id_b) = (pool.next_session_id(), pool.next_session_id());
        let rx_a = pool.register_dial("mac-a", id_a);
        let rx_b = pool.register_dial("mac-b", id_b);

        assert!(!*rx_a.borrow() && !*rx_b.borrow());
        assert!(pool.finish_dial("mac-a", id_a));
        assert!(pool.finish_dial("mac-b", id_b));
    }

    #[test]
    fn redialing_same_host_cancels_only_old_dial_and_preserves_other_host() {
        let pool = LinkPool::<FakeSession>::default();
        let (a1, b1, a2) = (
            pool.next_session_id(),
            pool.next_session_id(),
            pool.next_session_id(),
        );
        let rx_a1 = pool.register_dial("mac-a", a1);
        let rx_b1 = pool.register_dial("mac-b", b1);
        let rx_a2 = pool.register_dial("mac-a", a2);

        assert!(*rx_a1.borrow());
        assert!(!*rx_b1.borrow());
        assert!(!*rx_a2.borrow());
        assert!(!pool.finish_dial("mac-a", a1));
        assert!(pool.finish_dial("mac-a", a2));
        assert!(pool.finish_dial("mac-b", b1));
    }

    #[tokio::test]
    async fn cancel_sse_for_session_cancels_only_target_session_subscriptions() {
        let pool = LinkPool::<FakeSession>::default();
        pool.insert_session("mac-a", FakeSession::new(1, "mac-a"))
            .await;
        pool.insert_session("mac-b", FakeSession::new(2, "mac-b"))
            .await;
        let (_, mut rx1_a) = pool.register_sse(1).await.unwrap();
        let (_, mut rx1_b) = pool.register_sse(1).await.unwrap();
        let (_, mut rx2_a) = pool.register_sse(2).await.unwrap();

        pool.cancel_sse_for_session(1);

        assert!(rx1_a.try_recv().is_ok());
        assert!(rx1_b.try_recv().is_ok());
        assert!(is_pending(&mut rx2_a));
    }

    #[tokio::test]
    async fn unsubscribe_sse_cancels_only_specified_subscription() {
        let pool = LinkPool::<FakeSession>::default();
        pool.insert_session("mac-a", FakeSession::new(1, "mac-a"))
            .await;
        let (id1, mut rx1) = pool.register_sse(1).await.unwrap();
        let (_, mut rx2) = pool.register_sse(1).await.unwrap();

        pool.unsubscribe_sse(id1);

        assert!(rx1.try_recv().is_ok());
        assert!(is_pending(&mut rx2));
    }

    #[tokio::test]
    async fn resolve_session_enforces_strict_routing_and_rejects_unknown_or_ambiguous() {
        let pool = LinkPool::<FakeSession>::default();
        assert!(pool.resolve_session(None).await.is_err());
        assert!(pool.resolve_session(Some(999)).await.is_err());

        pool.insert_session("mac-a", FakeSession::new(1, "mac-a")).await;
        assert_eq!(pool.resolve_session(None).await.unwrap().id(), 1);
        assert_eq!(pool.resolve_session(Some(1)).await.unwrap().id(), 1);
        assert!(pool.resolve_session(Some(999)).await.is_err());

        pool.insert_session("mac-b", FakeSession::new(2, "mac-b")).await;
        assert_eq!(pool.resolve_session(Some(1)).await.unwrap().id(), 1);
        assert_eq!(pool.resolve_session(Some(2)).await.unwrap().id(), 2);
        assert!(pool.resolve_session(None).await.is_err());
        assert!(pool.resolve_session(Some(999)).await.is_err());
    }

    #[tokio::test]
    async fn insert_commit_and_remove_isolate_per_slot_and_per_session() {
        let pool = LinkPool::<FakeSession>::default();
        let _rx_a1 = pool.register_dial("mac-a", 1);
        let _rx_b1 = pool.register_dial("mac-b", 2);
        assert!(pool.commit_session("mac-a", FakeSession::new(1, "mac-a")).await.unwrap().is_empty());
        assert!(pool.commit_session("mac-b", FakeSession::new(2, "mac-b")).await.unwrap().is_empty());

        let (_, mut rx1) = pool.register_sse(1).await.unwrap();
        let (_, mut rx2) = pool.register_sse(2).await.unwrap();

        // Superseded dial is rejected atomically; newer dial replaces ONLY mac-a (session 1).
        let _rx_a3 = pool.register_dial("mac-a", 3);
        let _rx_a4 = pool.register_dial("mac-a", 4);
        assert!(pool.commit_session("mac-a", FakeSession::new(3, "mac-a")).await.is_err());
        let replaced = pool.commit_session("mac-a", FakeSession::new(4, "mac-a")).await.unwrap();
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].id(), 1);
        assert!(rx1.try_recv().is_ok());
        assert!(is_pending(&mut rx2));
        assert_eq!(pool.resolve_session(Some(4)).await.unwrap().id(), 4);
        assert!(
            pool.register_sse(1).await.is_err(),
            "retired session cannot register a late SSE"
        );

        let (_, mut rx4) = pool.register_sse(4).await.unwrap();
        assert_eq!(pool.remove_session(2).await.unwrap().id(), 2);
        assert!(rx2.try_recv().is_ok());
        assert!(is_pending(&mut rx4));
        assert_eq!(pool.resolve_session(Some(4)).await.unwrap().id(), 4);
    }

    #[tokio::test]
    async fn disconnect_all_cancels_all_dials_sse_and_closes_all_sessions() {
        let pool = LinkPool::<FakeSession>::default();
        let rx_dial_a = pool.register_dial("mac-a", 10);
        let rx_dial_b = pool.register_dial("mac-b", 11);
        let s1 = FakeSession::new(1, "mac-a");
        let s2 = FakeSession::new(2, "mac-b");
        pool.insert_session("mac-a", Arc::clone(&s1)).await;
        pool.insert_session("mac-b", Arc::clone(&s2)).await;
        let (_, mut rx_sse1) = pool.register_sse(1).await.unwrap();
        let (_, mut rx_sse2) = pool.register_sse(2).await.unwrap();

        pool.disconnect_all().await;

        assert!(*rx_dial_a.borrow() && *rx_dial_b.borrow());
        assert!(rx_sse1.try_recv().is_ok() && rx_sse2.try_recv().is_ok());
        assert!(s1.was_closed() && s2.was_closed());
        assert!(pool.resolve_session(Some(1)).await.is_err());
        assert!(pool.resolve_session(Some(2)).await.is_err());
        assert!(!pool.finish_dial("mac-a", 10) && !pool.finish_dial("mac-b", 11));
    }
}
