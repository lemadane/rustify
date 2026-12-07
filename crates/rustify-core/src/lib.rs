//! Native HTTP framework primitives with optional protocol extensions. See `Rustify` for application registration.
mod application;
mod config;
mod error;
mod handler;
mod hooks;
mod inject;
mod lifecycle;
mod plugin;
mod reply;
mod request;
mod route;
mod schema;
mod scope;
mod server;

pub use application::Rustify;
pub use bytes::Bytes;
pub use config::Config;
pub use error::{Diagnostic, Error, Result};
pub use handler::{Handler, HandlerFuture};
pub use http::{HeaderMap, Method, StatusCode, Uri};
pub use inject::Injection;
pub use reply::{Reply, Response, ResponseExt};
pub use request::Request;
pub use route::{Manifest, Route, RouteInfo, ScopeInfo, SourceLocation};
pub use schema::validate_schema;
pub use schemars::{JsonSchema, schema_for};
pub use serde_json::json;

pub use hooks::{ApplicationContext, ApplicationHook, ErrorHook, Hook, HookContext, HookOutcome};
pub use plugin::{Plugin, PluginOptions};

mod body;
mod transport;
pub use body::{BodyStream, SseEvent};
pub use transport::TransportEvent;
#[cfg(feature = "tls")]
mod tls;
#[cfg(feature = "tls")]
pub use tls::{TlsConfig, rustls};
#[cfg(feature = "websocket")]
mod websocket;
#[cfg(feature = "websocket")]
pub use websocket::{WebSocket, WebSocketMessage, WebSocketOptions};
#[cfg(feature = "multipart")]
mod multipart;
#[cfg(feature = "multipart")]
pub use multipart::{Multipart, MultipartField, MultipartOptions};

pub(crate) fn websocket_allowed(response: &Response) -> bool {
    #[cfg(feature = "websocket")]
    {
        websocket::valid_response(response)
    }
    #[cfg(not(feature = "websocket"))]
    {
        let _ = response;
        false
    }
}
