use crate::{StoreFuture, unavailable};
use rustify_core::{Hook, HookOutcome, Plugin, Reply, Request, Result, StatusCode};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Fixed window, starting with the first accepted request for a key.
#[derive(Clone, Copy, Debug)]
pub struct RateLimit {
    pub(crate) requests: u32,
    pub(crate) window: Duration,
}
impl RateLimit {
    pub fn new(requests: u32, window: Duration) -> Result<Self> {
        if requests == 0 || window.is_zero() || Instant::now().checked_add(window).is_none() {
            return Err(super::config_error(
                "Rate limit and window must be positive and representable",
            ));
        }
        Ok(Self { requests, window })
    }
    pub fn requests(&self) -> u32 {
        self.requests
    }
    pub fn window(&self) -> Duration {
        self.window
    }
}
#[derive(Clone, Copy, Debug)]
pub struct RateLimitDecision {
    pub allowed: bool,
    pub remaining: u32,
    pub retry_after: Duration,
}

/// Implement atomically; storage failures must fail closed. Namespace keys per policy.
pub trait RateLimitStore: Send + Sync + 'static {
    fn check<'a>(&'a self, key: &'a str, limit: RateLimit) -> StoreFuture<'a, RateLimitDecision>;
}
struct Window {
    end: Instant,
    count: u32,
}
/// Bounded, process-local storage. Expired entries are pruned on access; active entries are never evicted.
pub struct MemoryRateLimitStore {
    capacity: usize,
    windows: Mutex<HashMap<String, Window>>,
}
impl MemoryRateLimitStore {
    pub fn new(capacity: usize) -> Result<Self> {
        if capacity == 0 {
            return Err(super::config_error("Rate-limit capacity must be positive"));
        }
        Ok(Self {
            capacity,
            windows: Mutex::new(HashMap::new()),
        })
    }
    fn check_at(&self, key: &str, limit: RateLimit, now: Instant) -> Result<RateLimitDecision> {
        if key.is_empty() || key.len() > 1024 {
            return Err(super::config_error(
                "Rate-limit key must contain 1–1024 bytes",
            ));
        }
        let mut windows = super::lock(&self.windows);
        windows.retain(|_, window| window.end > now);
        if !windows.contains_key(key) && windows.len() >= self.capacity {
            return Err(unavailable());
        }
        let window = windows.entry(key.to_owned()).or_insert(Window {
            end: now + limit.window,
            count: 0,
        });
        let allowed = window.count < limit.requests;
        if allowed {
            window.count += 1;
        }
        Ok(RateLimitDecision {
            allowed,
            remaining: limit.requests.saturating_sub(window.count),
            retry_after: window.end.saturating_duration_since(now),
        })
    }
}
impl RateLimitStore for MemoryRateLimitStore {
    fn check<'a>(&'a self, key: &'a str, limit: RateLimit) -> StoreFuture<'a, RateLimitDecision> {
        Box::pin(async move { self.check_at(key, limit, Instant::now()) })
    }
}
/// Direct peer IP, never X-Forwarded-For/Forwarded. Injection must set peer_addr explicitly.
pub fn peer_ip(request: &Request) -> Result<String> {
    request
        .peer_addr()
        .map(|address| address.ip().to_string())
        .ok_or_else(|| {
            super::config_error(
                "No direct peer address; set an injection peer or supply a key function",
            )
        })
}
/// Install an OnRequest limiter. Key extraction and storage run before later hooks.
pub fn rate_limit<F>(
    plugin: &mut Plugin<'_>,
    limit: RateLimit,
    store: Arc<dyn RateLimitStore>,
    key: F,
) where
    F: Fn(&Request) -> Result<String> + Send + Sync + 'static,
{
    let key = Arc::new(key);
    plugin.add_hook(Hook::OnRequest, move |request| {
        let store = store.clone();
        let key = key.clone();
        async move {
            let key = key(&request)?;
            if key.is_empty() || key.len() > 1024 { return Err(super::config_error("Rate-limit key must contain 1–1024 bytes")); }
            let decision = store.check(&key, limit).await?;
            if !decision.allowed {
                let seconds = decision.retry_after.as_secs().saturating_add(u64::from(decision.retry_after.subsec_nanos() > 0)).max(1);
                return Ok(HookOutcome::Respond(Reply::new().status(StatusCode::TOO_MANY_REQUESTS)
                    .header("retry-after", &seconds.to_string())?.header("cache-control", "no-store")?
                    .json(rustify_core::json!({"code":"RUSTIFY_RATE_LIMIT_001", "message":"Rate limit exceeded"}))?));
            }
            Ok(request.into())
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_window_boundary_and_capacity_fail_closed() {
        let store = MemoryRateLimitStore::new(1).unwrap();
        let limit = RateLimit::new(2, Duration::from_secs(10)).unwrap();
        let now = Instant::now();
        assert!(store.check_at("a", limit, now).unwrap().allowed);
        assert!(store.check_at("a", limit, now).unwrap().allowed);
        assert!(
            !store
                .check_at("a", limit, now + Duration::from_secs(9))
                .unwrap()
                .allowed
        );
        assert_eq!(store.check_at("b", limit, now).unwrap_err().status(), 503);
        assert!(
            store
                .check_at("b", limit, now + Duration::from_secs(10))
                .unwrap()
                .allowed
        );
    }
}
