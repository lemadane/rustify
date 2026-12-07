use crate::{Error, Result, StatusCode};
use std::time::Duration;

/// Resource limits. Request timeout covers body collection and handler execution.
#[derive(Debug, Clone)]
pub struct Config {
    pub body_limit: usize,
    pub request_timeout: Duration,
    pub header_timeout: Duration,
    pub shutdown_timeout: Duration,
    pub max_connections: usize,
    pub transport_idle_timeout: Duration,
    pub stream_idle_timeout: Duration,
    pub tls_handshake_timeout: Duration,
    pub max_http2_streams: u32,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            body_limit: 1024 * 1024,
            request_timeout: Duration::from_secs(30),
            header_timeout: Duration::from_secs(10),
            shutdown_timeout: Duration::from_secs(30),
            max_connections: 1024,
            transport_idle_timeout: Duration::from_secs(60),
            stream_idle_timeout: Duration::from_secs(30),
            tls_handshake_timeout: Duration::from_secs(10),
            max_http2_streams: 128,
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        if [
            self.request_timeout,
            self.header_timeout,
            self.shutdown_timeout,
            self.transport_idle_timeout,
            self.stream_idle_timeout,
            self.tls_handshake_timeout,
        ]
        .iter()
        .any(|duration| std::time::Instant::now().checked_add(*duration).is_none())
            || self.transport_idle_timeout.is_zero()
            || self.stream_idle_timeout.is_zero()
            || self.tls_handshake_timeout.is_zero()
            || self.max_http2_streams == 0
            || self.body_limit == 0
            || self.max_connections == 0
            || self.max_connections > tokio::sync::Semaphore::MAX_PERMITS
            || self.request_timeout.is_zero()
            || self.header_timeout.is_zero()
            || self.shutdown_timeout.is_zero()
        {
            return Err(Error::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RUSTIFY_CONFIG_001",
                "Resource limits and timeouts must be positive; max_connections must fit a Tokio semaphore",
                "Use Config::default() or supply positive, supported limits.",
            ));
        }
        Ok(())
    }
}
