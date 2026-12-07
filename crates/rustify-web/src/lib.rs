//! Rustify — built for humans, engineered for AI agents, powered by Rust.
//!
//! ```no_run
//! use rustify_web::prelude::*;
//! #[tokio::main]
//! async fn main() -> Result<()> {
//!     let mut app = Rustify::new();
//!     app.get("/", async |_request, reply| {
//!         reply.json(json!({ "message": "Hello World" }))
//!     })?;
//!     app.listen("127.0.0.1:3000").await
//! }
//! ```
pub use rustify_core::*;

/// Common application types and JSON helpers.
pub mod prelude {
    pub use crate::{
        ApplicationContext, ApplicationHook, BodyStream, Config, Error, ErrorHook, Hook,
        HookContext, HookOutcome, JsonSchema, Method, Plugin, PluginOptions, Reply, Request,
        Response, ResponseExt, Result, Route, Rustify, SseEvent, StatusCode, TransportEvent, json,
    };
}

/// Optional security plugins; enable the `security` feature.
#[cfg(feature = "security")]
pub use rustify_security as security;

/// Optional application infrastructure; enable individual features or `ecosystem`.
#[cfg(any(
    feature = "sqlite",
    feature = "jobs",
    feature = "cache",
    feature = "templates"
))]
pub use rustify_ecosystem as ecosystem;

/// Optional OpenAPI, static files, and explicit MCP tools.
#[cfg(any(feature = "openapi", feature = "static-files", feature = "mcp"))]
pub use rustify_tooling as tooling;

/// Optional SQL-first database API.
#[cfg(feature = "sql")]
pub use rustify_sql as sql;
