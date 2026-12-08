//! `LRUExpireCache` d'apimachinery : taille bornée, éviction du moins récemment utilisé, durée de
//! vie par entrée. L'horloge est injectée pour tester l'expiration.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// Une horloge monotone injectable.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// L'horloge du système.
#[must_use]
pub fn system_clock() -> Clock {
    Arc::new(Instant::now)
}

struct Entry<V> {
    value: V,
    expires: Instant,
    used: u64,
}

pub(crate) struct ExpireCache<V> {
    cap: usize,
    tick: u64,
    entries: HashMap<String, Entry<V>>,
    clock: Clock,
}

impl<V: Clone> ExpireCache<V> {
    pub(crate) fn new(cap: usize, clock: Clock) -> Self {
        Self {
            cap,
            tick: 0,
            entries: HashMap::new(),
            clock,
        }
    }

    pub(crate) fn get(&mut self, key: &str) -> Option<V> {
        let now = (self.clock)();
        self.tick += 1;
        let tick = self.tick;
        match self.entries.get_mut(key) {
            Some(e) if now < e.expires => {
                e.used = tick;
                Some(e.value.clone())
            }
            Some(_) => {
                self.entries.remove(key);
                None
            }
            None => None,
        }
    }

    pub(crate) fn add(&mut self, key: &str, value: V, ttl: std::time::Duration) {
        let expires = (self.clock)() + ttl;
        self.tick += 1;
        if !self.entries.contains_key(key)
            && self.entries.len() >= self.cap
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(
            key.to_owned(),
            Entry {
                value,
                expires,
                used: self.tick,
            },
        );
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;

    #[test]
    fn expires_and_evicts_lru() {
        let t0 = Instant::now();
        let now = Arc::new(Mutex::new(t0));
        let n = Arc::clone(&now);
        let clock: Clock =
            Arc::new(move || *n.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        let mut c = ExpireCache::new(2, clock);
        c.add("a", 1, Duration::from_secs(10));
        c.add("b", 2, Duration::from_secs(10));
        assert_eq!(c.get("a"), Some(1));
        c.add("c", 3, Duration::from_secs(10));
        assert_eq!(c.get("b"), None, "b est le moins récemment utilisé");
        assert_eq!(c.get("a"), Some(1));
        *now.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = t0 + Duration::from_secs(10);
        assert_eq!(c.get("a"), None, "expiré");
    }
}
