//! Optional scoped security plugins. See docs/security.md in the workspace.
mod auth;
mod cookies;
mod cors;
mod rate_limit;
mod session;
#[cfg(feature = "session-auth")]
pub mod session_auth;

pub use auth::{Principal, authorize, bearer_auth};
pub use cookie::{Key, SameSite};
pub use cookies::{CookieOptions, Cookies, cookies};
pub use cors::{CorsConfig, cors};
pub use rate_limit::{
    MemoryRateLimitStore, RateLimit, RateLimitDecision, RateLimitStore, peer_ip, rate_limit,
};
use rustify_core::{Error, Result, StatusCode};
pub use session::{
    MemorySessionStore, Session, SessionConfig, SessionRecord, SessionStore, sessions,
};
use std::{future::Future, pin::Pin};

/// Object-safe async storage operation. Implementations must be cancellation-safe.
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

fn config_error(message: &str) -> Error {
    Error::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "RUSTIFY_SECURITY_001",
        message,
        "Check security plugin configuration and registration order.",
    )
}
fn reject(code: &str, status: StatusCode, message: &str) -> Error {
    Error::new(
        status,
        code,
        message,
        "Check the application's access policy and request credentials.",
    )
}
fn unavailable() -> Error {
    reject(
        "RUSTIFY_SECURITY_002",
        StatusCode::SERVICE_UNAVAILABLE,
        "Security storage unavailable",
    )
}
fn lock<T>(value: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}
