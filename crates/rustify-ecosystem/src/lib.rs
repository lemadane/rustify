//! Optional, explicitly installed application infrastructure.
//! Core HTTP applications do not need any of these features.

#[cfg(feature = "s3")]
pub mod s3;

#[cfg(feature = "cache")]
pub mod cache;
#[cfg(feature = "jobs")]
pub mod jobs;
#[cfg(feature = "sqlite")]
pub mod sqlite;
#[cfg(feature = "templates")]
pub mod templates;

#[cfg(any(
    feature = "s3",
    feature = "sqlite",
    feature = "jobs",
    feature = "cache",
    feature = "templates"
))]
fn error(code: &'static str, message: &'static str) -> rustify_core::Error {
    rustify_core::Error::new(
        rustify_core::StatusCode::SERVICE_UNAVAILABLE,
        code,
        message,
        "Check integration configuration, lifecycle, and backing service availability.",
    )
}
