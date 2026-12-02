//! Cached device authentication. Database reads run outside the cache lock.
use crossagents_core::{CoreError, Device, DeviceLevel, DeviceOs, Store};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
pub(crate) struct Devices {
    cache: Mutex<Cache>,
    ttl: Duration,
}
impl Default for Devices {
    fn default() -> Self {
        Self::with_ttl(Duration::from_secs(60))
    }
}
#[derive(Default)]
struct Cache {
    entries: HashMap<String, Cached>,
    generation: u64,
}
struct Cached {
    device: Device,
    seen: Instant,
    cancel: CancellationToken,
}
pub(crate) fn hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
impl Devices {
    pub(crate) fn with_ttl(ttl: Duration) -> Self {
        Self {
            cache: Mutex::default(),
            ttl,
        }
    }

    pub(crate) async fn authenticate(
        &self,
        store: &dyn Store,
        token: &str,
    ) -> Result<Option<(Device, CancellationToken)>, CoreError> {
        self.authenticate_reporting(store, token, None).await
    }

    /// Authenticates, then records the system the request reported when it differs from the
    /// one on file. The cached device follows the write, so an unchanged report never writes.
    pub(crate) async fn authenticate_reporting(
        &self,
        store: &dyn Store,
        token: &str,
        os: Option<DeviceOs>,
    ) -> Result<Option<(Device, CancellationToken)>, CoreError> {
        let Some((mut device, cancel)) = self.lookup(store, token).await? else {
            return Ok(None);
        };
        let Some(os) = os.filter(|os| device.os != Some(*os)) else {
            return Ok(Some((device, cancel)));
        };
        store.set_device_os(&device.id, os).await?;
        device.os = Some(os);
        let mut cache = self.cache.lock().await;
        // A revoke in between removed the entry; then there is nothing to follow.
        if let Some(entry) = cache.entries.get_mut(&hash(token))
            && entry.device.id == device.id
        {
            entry.device.os = Some(os);
        }
        Ok(Some((device, cancel)))
    }

    async fn lookup(
        &self,
        store: &dyn Store,
        token: &str,
    ) -> Result<Option<(Device, CancellationToken)>, CoreError> {
        if !token.starts_with("cad_") {
            return Ok(None);
        }
        let hash = hash(token);
        loop {
            let generation = {
                let cache = self.cache.lock().await;
                if let Some(entry) = cache.entries.get(&hash)
                    && entry.seen.elapsed() < self.ttl
                {
                    return Ok(Some((entry.device.clone(), entry.cancel.clone())));
                }
                cache.generation
            };
            let checked_at = Instant::now();
            let device = store.device_by_hash(&hash).await?;
            if let Some(device) = &device {
                store.touch_device(&device.id).await?;
            }
            let mut cache = self.cache.lock().await;
            if cache.generation != generation {
                continue;
            }
            let Some(device) = device else {
                if let Some(old) = cache.entries.remove(&hash) {
                    old.cancel.cancel();
                }
                return Ok(None);
            };
            let cancel = cache
                .entries
                .get(&hash)
                .map(|e| e.cancel.clone())
                .unwrap_or_default();
            cache.entries.insert(
                hash.clone(),
                Cached {
                    device: device.clone(),
                    seen: checked_at,
                    cancel: cancel.clone(),
                },
            );
            return Ok(Some((device, cancel)));
        }
    }
    pub(crate) async fn set_level(
        &self,
        store: &dyn Store,
        id: &str,
        level: DeviceLevel,
    ) -> Result<Device, CoreError> {
        let device = store.set_device_level(id, level).await?;
        let mut cache = self.cache.lock().await;
        cache.generation += 1;
        for entry in cache.entries.values_mut() {
            if entry.device.id == id {
                entry.device.level = device.level;
            }
        }
        Ok(device)
    }
    pub(crate) async fn rename(
        &self,
        store: &dyn Store,
        id: &str,
        name: &str,
    ) -> Result<Device, CoreError> {
        let device = store.rename_device(id, name).await?;
        let mut cache = self.cache.lock().await;
        cache.generation += 1;
        for entry in cache.entries.values_mut() {
            if entry.device.id == id {
                entry.device.name = device.name.clone();
            }
        }
        Ok(device)
    }
    pub(crate) async fn revoke(&self, store: &dyn Store, id: &str) -> Result<Device, CoreError> {
        let device = store.revoke_device(id).await?;
        let mut cache = self.cache.lock().await;
        cache.generation += 1;
        cache.entries.retain(|_, entry| {
            if entry.device.id == id {
                entry.cancel.cancel();
                false
            } else {
                true
            }
        });
        Ok(device)
    }
    pub(crate) async fn cancellation(&self, id: &str) -> Option<CancellationToken> {
        self.cache
            .lock()
            .await
            .entries
            .values()
            .find(|e| e.device.id == id)
            .map(|e| e.cancel.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use crossagents_store_sqlite::SqliteStore;

    const TOKEN: &str = "cad_test_token_123";

    async fn seeded(level: DeviceLevel) -> SqliteStore {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let device = Device {
            id: "dev-1".into(),
            name: "phone".into(),
            level,
            created_at: Utc::now(),
            last_seen_at: None,
            os: None,
        };
        store.insert_device(&device, &hash(TOKEN)).await.unwrap();
        store
    }

    async fn last_seen(store: &SqliteStore) -> Option<chrono::DateTime<Utc>> {
        store.list_devices().await.unwrap()[0].last_seen_at
    }

    async fn level(cache: &Devices, store: &SqliteStore) -> Option<DeviceLevel> {
        let (device, _) = cache.authenticate(store, TOKEN).await.unwrap()?;
        Some(device.level)
    }

    #[tokio::test]
    async fn mutations_update_cache_generation_and_revoke_cancels() {
        let store = seeded(DeviceLevel::Read).await;
        let devices = Devices::default();
        let (authed, cancel) = devices.authenticate(&store, TOKEN).await.unwrap().unwrap();
        assert_eq!(authed.level, DeviceLevel::Read);
        assert!(!cancel.is_cancelled());

        let updated = devices
            .set_level(&store, "dev-1", DeviceLevel::Write)
            .await
            .unwrap();
        assert_eq!(updated.level, DeviceLevel::Write);
        assert_eq!(
            devices
                .authenticate(&store, TOKEN)
                .await
                .unwrap()
                .unwrap()
                .0
                .level,
            DeviceLevel::Write
        );

        let renamed = devices.rename(&store, "dev-1", "tablet").await.unwrap();
        assert_eq!(renamed.name, "tablet");
        assert_eq!(
            devices
                .authenticate(&store, TOKEN)
                .await
                .unwrap()
                .unwrap()
                .0
                .name,
            "tablet"
        );

        let revoked = devices.revoke(&store, "dev-1").await.unwrap();
        assert_eq!(revoked.id, "dev-1");
        assert!(cancel.is_cancelled());
        assert!(devices.cancellation("dev-1").await.is_none());
        assert!(devices.authenticate(&store, TOKEN).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn only_the_token_hash_is_stored() {
        let store = seeded(DeviceLevel::Read).await;
        let digest = hash(TOKEN);
        assert_eq!(digest.len(), 64);
        assert_ne!(digest, TOKEN);
        assert!(store.device_by_hash(&digest).await.unwrap().is_some());
        assert!(store.device_by_hash(TOKEN).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn last_seen_is_written_at_most_once_per_minute_across_caches() {
        let store = seeded(DeviceLevel::Read).await;
        assert!(last_seen(&store).await.is_none());
        Devices::default()
            .authenticate(&store, TOKEN)
            .await
            .unwrap()
            .unwrap();
        let first = last_seen(&store).await.unwrap();
        // Independent cache (as after a hub restart): storage still enforces the minute limit.
        Devices::default()
            .authenticate(&store, TOKEN)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(last_seen(&store).await, Some(first));
    }

    #[tokio::test]
    async fn cached_device_is_reloaded_after_expiry() {
        let store = seeded(DeviceLevel::Read).await;
        let cache = Devices::with_ttl(Duration::from_millis(20));
        assert_eq!(level(&cache, &store).await, Some(DeviceLevel::Read));
        // Behind the cache's back: it only notices once its entry has expired.
        store
            .set_device_level("dev-1", DeviceLevel::Admin)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(level(&cache, &store).await, Some(DeviceLevel::Admin));
        store.revoke_device("dev-1").await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(level(&cache, &store).await, None);
    }

    #[tokio::test]
    async fn concurrent_first_authentication_and_revoke_never_repopulate_the_cache() {
        let store = seeded(DeviceLevel::Read).await;
        let cache = Devices::default();
        let (auth, revoked) = tokio::join!(
            cache.authenticate(&store, TOKEN),
            cache.revoke(&store, "dev-1")
        );
        if let Some((_, cancel)) = auth.unwrap() {
            assert!(cancel.is_cancelled());
        }
        revoked.unwrap();
        assert!(cache.authenticate(&store, TOKEN).await.unwrap().is_none());
    }
}
