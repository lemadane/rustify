use crate::{CookieOptions, Cookies, StoreFuture, unavailable};
use rustify_core::{Hook, Plugin, Request, Result};
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

/// Absolute expiry. Stores must enforce it on load and update; updates must never resurrect IDs.
#[derive(Clone)]
pub struct SessionRecord {
    pub data: Map<String, Value>,
    pub expires_at: SystemTime,
}
/// Atomic operations. Create must not overwrite; update must not insert or extend expiry.
/// Delete must invalidate existing IDs so concurrent updates cannot recreate them.
/// Remote implementations must handle cancellation and ambiguous network failures conservatively.
pub trait SessionStore: Send + Sync + 'static {
    fn load<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<SessionRecord>>;
    fn create<'a>(&'a self, id: &'a str, record: SessionRecord) -> StoreFuture<'a, bool>;
    fn update<'a>(&'a self, id: &'a str, data: Map<String, Value>) -> StoreFuture<'a, bool>;
    fn delete<'a>(&'a self, id: &'a str) -> StoreFuture<'a, bool>;
}
/// Bounded process-local store. Expired records are pruned on access; restart loses sessions.
pub struct MemorySessionStore {
    capacity: usize,
    records: Mutex<HashMap<String, SessionRecord>>,
}
impl MemorySessionStore {
    pub fn new(capacity: usize) -> Result<Self> {
        if capacity == 0 {
            return Err(super::config_error("Session capacity must be positive"));
        }
        Ok(Self {
            capacity,
            records: Mutex::new(HashMap::new()),
        })
    }
    fn records(&self) -> std::sync::MutexGuard<'_, HashMap<String, SessionRecord>> {
        let mut records = super::lock(&self.records);
        let now = SystemTime::now();
        records.retain(|_, record| record.expires_at > now);
        records
    }
}
impl SessionStore for MemorySessionStore {
    fn load<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<SessionRecord>> {
        Box::pin(async move { Ok(self.records().get(id).cloned()) })
    }
    fn create<'a>(&'a self, id: &'a str, record: SessionRecord) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            let mut records = self.records();
            if records.contains_key(id) || record.expires_at <= SystemTime::now() {
                return Ok(false);
            }
            if records.len() >= self.capacity {
                return Err(unavailable());
            }
            records.insert(id.to_owned(), record);
            Ok(true)
        })
    }
    fn update<'a>(&'a self, id: &'a str, data: Map<String, Value>) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            let mut records = self.records();
            if let Some(record) = records.get_mut(id) {
                record.data = data;
                Ok(true)
            } else {
                Ok(false)
            }
        })
    }
    fn delete<'a>(&'a self, id: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(async move { Ok(self.records().remove(id).is_some()) })
    }
}
#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub cookie_name: String,
    pub cookie: CookieOptions,
    /// Absolute server-side lifetime from creation/rotation, not a sliding timeout.
    pub ttl: Duration,
    pub max_data_bytes: usize,
}
impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            cookie_name: "rustify.sid".into(),
            cookie: CookieOptions::default(),
            ttl: Duration::from_secs(1800),
            max_data_bytes: 16384,
        }
    }
}
struct SessionState {
    id: Option<String>,
    data: Map<String, Value>,
    destroyed: bool,
}
/// Request snapshot with immediately persisted mutations. Concurrent requests are last-writer-wins.
#[derive(Clone)]
pub struct Session {
    state: Arc<tokio::sync::Mutex<SessionState>>,
    store: Arc<dyn SessionStore>,
    config: Arc<SessionConfig>,
    cookies: Cookies,
}
impl Session {
    pub fn from_request(request: &Request) -> Result<Self> {
        request
            .context()
            .extension::<Self>()
            .ok_or_else(|| super::config_error("Install sessions before using Session"))
    }
    pub async fn get(&self, key: &str) -> Option<Value> {
        self.state.lock().await.data.get(key).cloned()
    }
    pub async fn insert(&self, key: &str, value: Value) -> Result<()> {
        let mut state = self.state.lock().await;
        let mut data = state.data.clone();
        data.insert(key.to_owned(), value);
        self.save(&mut state, data).await
    }
    pub async fn remove(&self, key: &str) -> Result<()> {
        let mut state = self.state.lock().await;
        let mut data = state.data.clone();
        data.remove(key);
        self.save(&mut state, data).await
    }
    async fn save(&self, state: &mut SessionState, data: Map<String, Value>) -> Result<()> {
        if state.destroyed {
            return Err(super::config_error("Session is invalidated"));
        }
        if serde_json::to_vec(&data)
            .map_err(|_| super::config_error("Invalid session data"))?
            .len()
            > self.config.max_data_bytes
        {
            return Err(super::config_error("Session data exceeds configured limit"));
        }
        if let Some(id) = &state.id {
            if !self.store.update(id, data.clone()).await? {
                return Err(unavailable());
            }
        } else {
            let id = self.create(data.clone()).await?;
            // Cookie construction was validated at installation; ID is fixed-size ASCII.
            self.cookies
                .set(&self.config.cookie_name, &id, &self.config.cookie)?;
            state.id = Some(id);
        }
        state.data = data;
        Ok(())
    }
    async fn create(&self, data: Map<String, Value>) -> Result<String> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| unavailable())?;
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let expires_at = SystemTime::now()
            .checked_add(self.config.ttl)
            .ok_or_else(|| super::config_error("Session TTL overflow"))?;
        if !self
            .store
            .create(&id, SessionRecord { data, expires_at })
            .await?
        {
            return Err(unavailable());
        }
        Ok(id)
    }
    /// Rotate after login/privilege changes. Old ID is invalidated before a new ID is created.
    /// After successful deletion, later failures cannot restore the old ID.
    /// A backend deletion error aborts rotation and does not guarantee invalidation.
    pub async fn regenerate(&self) -> Result<()> {
        let mut state = self.state.lock().await;
        if state.destroyed {
            return Err(super::config_error("Session is invalidated"));
        }
        state.destroyed = true;
        self.cookies
            .remove(&self.config.cookie_name, &self.config.cookie)?;
        if let Some(id) = &state.id
            && !self.store.delete(id).await?
        {
            return Err(unavailable());
        }
        state.id = None;
        let id = self.create(state.data.clone()).await?;
        self.cookies
            .set(&self.config.cookie_name, &id, &self.config.cookie)?;
        state.id = Some(id);
        state.destroyed = false;
        Ok(())
    }
    /// Rotate into fresh authentication data without first granting it to the old ID.
    /// Drops all prior data. Old-ID invalidation precedes new-record creation; failures
    /// after deletion never restore the old record. Use after credential verification.
    #[cfg(feature = "session-auth")]
    pub async fn regenerate_with(&self, data: Map<String, Value>) -> Result<()> {
        if serde_json::to_vec(&data)
            .map_err(|_| super::config_error("Invalid session data"))?
            .len()
            > self.config.max_data_bytes
        {
            return Err(super::config_error("Session data exceeds configured limit"));
        }
        let mut state = self.state.lock().await;
        if state.destroyed {
            return Err(super::config_error("Session is invalidated"));
        }
        state.destroyed = true;
        self.cookies
            .remove(&self.config.cookie_name, &self.config.cookie)?;
        if let Some(id) = &state.id
            && !self.store.delete(id).await?
        {
            return Err(unavailable());
        }
        state.id = None;
        state.data.clear();
        let id = self.create(data.clone()).await?;
        self.cookies
            .set(&self.config.cookie_name, &id, &self.config.cookie)?;
        state.id = Some(id);
        state.data = data;
        state.destroyed = false;
        Ok(())
    }
    /// Invalidate the server record and expire the browser cookie. Further writes fail.
    pub async fn destroy(&self) -> Result<()> {
        let mut state = self.state.lock().await;
        state.destroyed = true;
        state.data.clear();
        self.cookies
            .remove(&self.config.cookie_name, &self.config.cookie)?;
        if let Some(id) = &state.id {
            self.store.delete(id).await?;
        }
        state.id = None;
        Ok(())
    }
}
#[derive(Clone)]
pub(crate) struct Installed;
/// Install after cookies. No session is created until a mutation or explicit rotation.
pub fn sessions(
    plugin: &mut Plugin<'_>,
    mut config: SessionConfig,
    store: Arc<dyn SessionStore>,
) -> Result<()> {
    if plugin.state::<Installed>().is_some()
        || plugin.state::<super::cookies::Installed>().is_none()
    {
        return Err(super::config_error(
            "Install cookies first and sessions once per ancestry",
        ));
    }
    if config.ttl.is_zero()
        || config.ttl.as_secs() > u32::MAX.into()
        || config.ttl.subsec_nanos() != 0
        || SystemTime::now().checked_add(config.ttl).is_none()
        || config.max_data_bytes == 0
        || !config.cookie.http_only
    {
        return Err(super::config_error(
            "Sessions require HttpOnly, a positive whole-second TTL, and a positive data limit",
        ));
    }
    config.cookie.max_age_seconds = Some(config.ttl.as_secs() as u32);
    let probe = config.cookie.build(&config.cookie_name, &"0".repeat(64))?;
    if probe.encoded().to_string().len() > 4096 {
        return Err(super::config_error("Session cookie exceeds size limit"));
    }
    plugin.decorate(Installed);
    let config = Arc::new(config);
    plugin.add_hook(Hook::OnRequest, move |request| {
        let store = store.clone();
        let config = config.clone();
        async move {
            let cookies = Cookies::from_request(&request)?;
            let incoming = cookies.get(&config.cookie_name);
            let mut id = None;
            let mut data = Map::new();
            if let Some(candidate) = incoming
                .as_ref()
                .filter(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                && let Some(record) = store
                    .load(candidate)
                    .await?
                    .filter(|record| record.expires_at > SystemTime::now())
            {
                id = Some(candidate.clone());
                data = record.data;
            }
            if incoming.is_some() && id.is_none() {
                cookies.remove(&config.cookie_name, &config.cookie)?;
            }
            request.context().insert_extension(Session {
                state: Arc::new(tokio::sync::Mutex::new(SessionState {
                    id,
                    data,
                    destroyed: false,
                })),
                store,
                config,
                cookies,
            });
            Ok(request.into())
        }
    });
    // Session responses must not be shared by caches, including reads with no Set-Cookie.
    plugin.on_send(async |_, mut response| {
        response.headers_mut().insert(
            http::header::CACHE_CONTROL,
            http::HeaderValue::from_static("no-store"),
        );
        Ok(response)
    });
    Ok(())
}
