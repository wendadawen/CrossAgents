use std::collections::HashMap;

use crossagents_core::AgentId;

use super::Fold;

/// Each agent's fold, kept between requests so a long conversation is not rebuilt from its
/// first event every time it is opened: a request folds only the events after `scanned`. The
/// event log only grows, so a fold plus the events after it is the same as folding them all.
/// Least recently used folds go once there are more than [`FoldCache::MAX_ENTRIES`] or they
/// hold more than [`FoldCache::MAX_BYTES`] between them.
#[derive(Default)]
pub(crate) struct FoldCache {
    inner: std::sync::Mutex<CacheInner>,
}

#[derive(Default)]
struct CacheInner {
    slots: HashMap<AgentId, CacheEntry>,
    tick: u64,
}

struct CacheEntry {
    slot: std::sync::Arc<tokio::sync::Mutex<FoldSlot>>,
    bytes: usize,
    used: u64,
}

/// One agent's fold and the event seq it has read up to (every event of the agent with a seq
/// up to `scanned` is in `fold`).
#[derive(Default)]
pub(crate) struct FoldSlot {
    pub fold: Fold,
    pub scanned: u64,
}

impl FoldSlot {
    pub(crate) fn for_agent(agent: AgentId) -> Self {
        Self {
            fold: Fold::for_agent(agent),
            scanned: 0,
        }
    }
}

impl FoldCache {
    pub(crate) const MAX_ENTRIES: usize = 64;
    pub(crate) const MAX_BYTES: usize = 512 * 1024 * 1024;

    /// The agent's slot, locked: a second request for the same agent waits for the first and
    /// then reads the fold it left.
    pub(crate) async fn lock(&self, agent: AgentId) -> tokio::sync::OwnedMutexGuard<FoldSlot> {
        let slot = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.tick += 1;
            let tick = inner.tick;
            let entry = inner.slots.entry(agent).or_insert_with(|| CacheEntry {
                slot: std::sync::Arc::new(tokio::sync::Mutex::new(FoldSlot::for_agent(agent))),
                bytes: 0,
                used: tick,
            });
            entry.used = tick;
            entry.slot.clone()
        };
        slot.lock_owned().await
    }

    /// Records how big the agent's fold is now and lets the oldest folds go if over budget.
    pub(crate) fn sized(&self, agent: AgentId, bytes: usize) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = inner.slots.get_mut(&agent) {
            entry.bytes = bytes;
        }
        loop {
            let total: usize = inner.slots.values().map(|e| e.bytes).sum();
            if inner.slots.len() <= Self::MAX_ENTRIES && total <= Self::MAX_BYTES {
                break;
            }
            let oldest = inner
                .slots
                .iter()
                .filter(|(id, _)| **id != agent)
                .min_by_key(|(_, e)| e.used)
                .map(|(id, _)| *id);
            match oldest {
                Some(id) => {
                    inner.slots.remove(&id);
                }
                None => break,
            }
        }
    }

    /// Forgets the agent's fold (its events are no longer what the fold was built from).
    pub(crate) fn forget(&self, agent: AgentId) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.slots.remove(&agent);
    }


    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.inner.lock().unwrap().slots.len()
    }
}
