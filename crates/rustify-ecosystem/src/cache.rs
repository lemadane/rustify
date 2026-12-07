//! Bounded process-local byte cache. Expiration is absolute, never sliding.
use bytes::Bytes;
use rustify_core::{Plugin, Result};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

struct Entry {
    value: Bytes,
    expires: Instant,
}
struct State {
    entries: HashMap<String, Entry>,
    epoch: Arc<()>,
}
/// Token for rejecting a stale cache fill after any invalidation.
#[derive(Clone)]
pub struct CacheToken(Arc<()>);
/// Clones share state. Limits bound entry count, key length, and each value size.
#[derive(Clone)]
pub struct MemoryCache {
    state: Arc<Mutex<State>>,
    capacity: usize,
    max_value_bytes: usize,
}
impl MemoryCache {
    pub fn new(capacity: usize, max_value_bytes: usize) -> Result<Self> {
        if capacity == 0 || max_value_bytes == 0 {
            return Err(invalid());
        }
        Ok(Self {
            state: Arc::new(Mutex::new(State {
                entries: HashMap::new(),
                epoch: Arc::new(()),
            })),
            capacity,
            max_value_bytes,
        })
    }
    /// Reads do not extend expiry. Returned bytes remain valid after invalidation.
    pub fn get(&self, key: &str) -> Option<Bytes> {
        let mut state = self.state.lock().expect("cache poisoned");
        if state
            .entries
            .get(key)
            .is_some_and(|entry| entry.expires <= Instant::now())
        {
            state.entries.remove(key);
        }
        state.entries.get(key).map(|entry| entry.value.clone())
    }
    /// Capture before reading the backing store, then use `insert_if_current`.
    pub fn token(&self) -> CacheToken {
        CacheToken(self.state.lock().expect("cache poisoned").epoch.clone())
    }
    pub fn insert(
        &self,
        key: impl Into<String>,
        value: impl Into<Bytes>,
        ttl: Duration,
    ) -> Result<()> {
        self.put(key.into(), value.into(), ttl, None).map(|_| ())
    }
    /// False means an invalidation happened since the token was captured.
    pub fn insert_if_current(
        &self,
        key: impl Into<String>,
        value: impl Into<Bytes>,
        ttl: Duration,
        token: &CacheToken,
    ) -> Result<bool> {
        self.put(key.into(), value.into(), ttl, Some(token))
    }
    fn put(
        &self,
        key: String,
        value: Bytes,
        ttl: Duration,
        token: Option<&CacheToken>,
    ) -> Result<bool> {
        if key.is_empty() || key.len() > 1024 || value.len() > self.max_value_bytes || ttl.is_zero()
        {
            return Err(invalid());
        }
        let expires = Instant::now().checked_add(ttl).ok_or_else(invalid)?;
        let mut state = self.state.lock().expect("cache poisoned");
        if token.is_some_and(|token| !Arc::ptr_eq(&token.0, &state.epoch)) {
            return Ok(false);
        }
        state
            .entries
            .retain(|_, entry| entry.expires > Instant::now());
        if !state.entries.contains_key(&key) && state.entries.len() >= self.capacity {
            return Err(super::error("RUSTIFY_CACHE_002", "Cache capacity reached"));
        }
        // Copy slices so a small cached slice cannot retain an unbounded backing allocation.
        state.entries.insert(
            key,
            Entry {
                value: Bytes::copy_from_slice(&value),
                expires,
            },
        );
        Ok(true)
    }
    pub fn invalidate(&self, key: &str) {
        let mut state = self.state.lock().expect("cache poisoned");
        state.epoch = Arc::new(());
        state.entries.remove(key);
    }
    pub fn clear(&self) {
        let mut state = self.state.lock().expect("cache poisoned");
        state.epoch = Arc::new(());
        state.entries.clear();
    }
}
fn invalid() -> rustify_core::Error {
    super::error(
        "RUSTIFY_CACHE_001",
        "Invalid cache limits, key, value size, or expiration",
    )
}
pub fn cache(plugin: &mut Plugin<'_>, cache: MemoryCache) -> Result<()> {
    if plugin.state::<MemoryCache>().is_some() {
        return Err(super::error(
            "RUSTIFY_CACHE_001",
            "Cache already installed in this scope ancestry",
        ));
    }
    plugin.decorate(cache);
    Ok(())
}
