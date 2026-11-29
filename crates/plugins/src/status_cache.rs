//! Shared proxy-aware TTL cache for account status/model probes.
//!
//! Keying entries by `(home, normalized_proxy)` guarantees that changing an account's
//! proxy (or the Hub's default proxy passed through `with_effective_proxy`) naturally misses
//! stale readings without relying on ad-hoc invalidation in every provider.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crossagents_core::Account;

pub(crate) type CacheKey = (PathBuf, Option<String>);

pub(crate) struct ProxyAwareTtlCache<V> {
    ttl: Duration,
    entries: Mutex<HashMap<CacheKey, (Instant, V)>>,
}

impl<V: Clone> ProxyAwareTtlCache<V> {
    pub(crate) fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Mutex::default(),
        }
    }

    pub(crate) fn key(account: &Account) -> CacheKey {
        let proxy = account
            .proxy
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        (account.home.clone(), proxy)
    }

    pub(crate) fn get(&self, account: &Account) -> Option<V> {
        self.get_within(account, self.ttl)
    }

    pub(crate) fn get_within(&self, account: &Account, ttl: Duration) -> Option<V> {
        let key = Self::key(account);
        self.entries
            .lock()
            .unwrap()
            .get(&key)
            .filter(|(at, _)| at.elapsed() < ttl)
            .map(|(_, value)| value.clone())
    }

    pub(crate) fn get_if<F>(&self, account: &Account, ttl_for: F) -> Option<V>
    where
        F: FnOnce(&V) -> Duration,
    {
        let key = Self::key(account);
        self.entries
            .lock()
            .unwrap()
            .get(&key)
            .filter(|(at, value)| at.elapsed() < ttl_for(value))
            .map(|(_, value)| value.clone())
    }

    pub(crate) fn get_any(&self, account: &Account) -> Option<V> {
        let key = Self::key(account);
        self.entries
            .lock()
            .unwrap()
            .get(&key)
            .map(|(_, value)| value.clone())
    }

    pub(crate) fn contains(&self, account: &Account) -> bool {
        let key = Self::key(account);
        self.entries.lock().unwrap().contains_key(&key)
    }

    pub(crate) fn insert(&self, account: &Account, value: V) {
        let key = Self::key(account);
        self.entries
            .lock()
            .unwrap()
            .insert(key, (Instant::now(), value));
    }

    pub(crate) fn invalidate_home(&self, home: &Path) {
        self.entries
            .lock()
            .unwrap()
            .retain(|(cached_home, _), _| cached_home != home);
    }

    pub(crate) fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn acct(home: &str, proxy: Option<&str>) -> Account {
        Account {
            id: "test".into(),
            provider: "claude".into(),
            label: "test".into(),
            home: PathBuf::from(home),
            created_at: Utc::now(),
            codebuddy_site: None,
            egress: None,
            proxy: proxy.map(str::to_owned),
        }
    }

    #[test]
    fn misses_when_proxy_changes_and_invalidates_by_home() {
        let cache = ProxyAwareTtlCache::new(Duration::from_secs(60));
        let a_http = acct("/tmp/a", Some("http://127.0.0.1:7890"));
        let a_socks = acct("/tmp/a", Some("socks5://127.0.0.1:1080"));
        let b_http = acct("/tmp/b", Some("http://127.0.0.1:7890"));

        cache.insert(&a_http, "v-http".to_owned());
        cache.insert(&b_http, "v-b".to_owned());

        assert_eq!(cache.get(&a_http).as_deref(), Some("v-http"));
        assert_eq!(cache.get(&a_socks), None);
        assert_eq!(cache.get(&b_http).as_deref(), Some("v-b"));

        cache.invalidate_home(Path::new("/tmp/a"));
        assert_eq!(cache.get(&a_http), None);
        assert_eq!(cache.get(&b_http).as_deref(), Some("v-b"));
    }
}
