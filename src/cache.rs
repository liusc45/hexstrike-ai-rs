use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::util::lock;

struct Entry {
    value: Value,
    inserted: Instant,
    last_used: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<String, Entry>,
    hits: u64,
    misses: u64,
    evictions: u64,
    sequence: u64,
}

pub struct Cache {
    inner: Mutex<Inner>,
    max_size: usize,
    ttl: Duration,
}

impl Cache {
    pub fn new(max_size: usize, ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            max_size,
            ttl,
        }
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        let mut inner = lock(&self.inner);
        let fresh = inner
            .entries
            .get(key)
            .is_some_and(|entry| entry.inserted.elapsed() <= self.ttl);
        if !fresh {
            inner.entries.remove(key);
            inner.misses += 1;
            return None;
        }
        inner.hits += 1;
        inner.sequence += 1;
        let sequence = inner.sequence;
        let entry = inner.entries.get_mut(key)?;
        entry.last_used = sequence;
        Some(entry.value.clone())
    }

    pub fn set(&self, key: String, value: Value) {
        if self.max_size == 0 {
            return;
        }
        let mut inner = lock(&self.inner);
        while inner.entries.len() >= self.max_size {
            let oldest = inner
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(oldest) => {
                    inner.entries.remove(&oldest);
                    inner.evictions += 1;
                }
                None => break,
            }
        }
        inner.sequence += 1;
        let last_used = inner.sequence;
        inner.entries.insert(
            key,
            Entry {
                value,
                inserted: Instant::now(),
                last_used,
            },
        );
    }

    pub fn clear(&self) {
        let mut inner = lock(&self.inner);
        inner.entries.clear();
        inner.hits = 0;
        inner.misses = 0;
        inner.evictions = 0;
    }

    pub fn stats(&self) -> Value {
        let inner = lock(&self.inner);
        let requests = inner.hits + inner.misses;
        let hit_rate = if requests > 0 {
            inner.hits as f64 / requests as f64 * 100.0
        } else {
            0.0
        };
        json!({
            "size": inner.entries.len(),
            "max_size": self.max_size,
            "hit_rate": format!("{hit_rate:.1}%"),
            "hits": inner.hits,
            "misses": inner.misses,
            "evictions": inner.evictions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_hits_and_misses() {
        let cache = Cache::new(10, Duration::from_secs(60));
        assert!(cache.get("a").is_none());
        cache.set("a".into(), json!({"success": true}));
        assert_eq!(cache.get("a"), Some(json!({"success": true})));
        let stats = cache.stats();
        assert_eq!(stats["hit_rate"], "50.0%");
        assert_eq!(stats["hits"], 1);
        assert_eq!(stats["misses"], 1);
        assert_eq!(stats["size"], 1);
    }

    #[test]
    fn expiry_counts_from_insertion_not_from_the_last_hit() {
        let cache = Cache::new(10, Duration::from_millis(150));
        cache.set("a".into(), json!(1));
        std::thread::sleep(Duration::from_millis(90));
        assert_eq!(cache.get("a"), Some(json!(1)));
        std::thread::sleep(Duration::from_millis(90));
        assert_eq!(cache.get("a"), None);
        assert_eq!(cache.stats()["size"], 0);
    }

    #[test]
    fn evicts_least_recently_used_at_capacity() {
        let cache = Cache::new(2, Duration::from_secs(60));
        cache.set("a".into(), json!(1));
        cache.set("b".into(), json!(2));
        assert_eq!(cache.get("a"), Some(json!(1)));
        cache.set("c".into(), json!(3));
        assert!(cache.get("b").is_none());
        assert_eq!(cache.get("a"), Some(json!(1)));
        assert_eq!(cache.stats()["evictions"], 1);
        cache.clear();
        assert_eq!(cache.stats()["hits"], 0);
        assert_eq!(cache.stats()["size"], 0);
    }

    #[test]
    fn eviction_order_is_deterministic_without_sleeping() {
        for _ in 0..200 {
            let cache = Cache::new(2, Duration::from_secs(60));
            cache.set("a".into(), json!(1));
            cache.set("b".into(), json!(2));
            cache.set("c".into(), json!(3));
            assert!(cache.get("a").is_none());
            assert_eq!(cache.get("b"), Some(json!(2)));
        }
    }

    #[test]
    fn zero_capacity_stays_empty() {
        let cache = Cache::new(0, Duration::from_secs(60));
        cache.set("a".into(), json!(1));
        assert_eq!(cache.stats()["size"], 0);
        assert!(cache.get("a").is_none());
    }

    #[test]
    fn overwriting_a_key_at_capacity_evicts_the_oldest_like_python() {
        let cache = Cache::new(2, Duration::from_secs(60));
        cache.set("a".into(), json!(1));
        cache.set("b".into(), json!(2));
        cache.set("a".into(), json!(9));
        let stats = cache.stats();
        assert_eq!(stats["evictions"], 1);
        assert_eq!(stats["size"], 2);
        assert_eq!(cache.get("b"), Some(json!(2)));
        assert_eq!(cache.get("a"), Some(json!(9)));
    }
}
