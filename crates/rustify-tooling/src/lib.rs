//! Optional application tooling. Nothing is exposed to HTTP or MCP implicitly.
mod manifest;
pub use manifest::validate_manifest;
#[cfg(feature = "mcp")]
pub mod mcp;
#[cfg(feature = "openapi")]
pub mod openapi;
#[cfg(feature = "static-files")]
pub mod static_files;
fn error(code: &'static str, message: impl Into<String>) -> rustify_core::Error {
    rustify_core::Error::new(
        rustify_core::StatusCode::INTERNAL_SERVER_ERROR,
        code,
        message,
        "Check the tooling guide and explicitly registered capabilities.",
    )
}
