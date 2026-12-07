use http::StatusCode;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};

pub type Result<T = ()> = std::result::Result<T, Error>;

/// Stable, serializable diagnostic. Context never includes request bodies or headers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: String,
    pub message: String,
    pub suggestion: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct Error {
    status: StatusCode,
    diagnostic: Box<Diagnostic>,
}

impl Error {
    pub fn new(
        status: StatusCode,
        code: impl Into<String>,
        message: impl Into<String>,
        suggestion: impl Into<String>,
    ) -> Self {
        Self {
            status,
            diagnostic: Box::new(Diagnostic {
                code: code.into(),
                severity: "error".into(),
                message: message.into(),
                suggestion: suggestion.into(),
                context: BTreeMap::new(),
            }),
        }
    }
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "RUSTIFY_REQUEST_001",
            message,
            "Check the request format and required fields.",
        )
    }
    /// Internal details are available to the application but redacted from default HTTP responses.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "RUSTIFY_INTERNAL_001",
            message,
            "Inspect application diagnostics.",
        )
    }
    pub fn with_context(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.diagnostic.context.insert(key.into(), value.into());
        self
    }
    pub fn status(&self) -> StatusCode {
        self.status
    }
    pub fn diagnostic(&self) -> &Diagnostic {
        &self.diagnostic
    }
    pub(crate) fn timeout() -> Self {
        Self::new(
            StatusCode::REQUEST_TIMEOUT,
            "RUSTIFY_TIMEOUT_001",
            "Request deadline exceeded",
            "Complete the request within the configured deadline.",
        )
    }
    pub(crate) fn body_limit() -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "RUSTIFY_BODY_001",
            "Request body exceeds the configured limit",
            "Send a smaller body.",
        )
    }
}
impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}: {}",
            self.diagnostic.code, self.diagnostic.message
        )
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::internal(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_is_machine_readable() {
        let error = Error::bad_request("Missing field").with_context("field", "name");
        let value = serde_json::to_value(error.diagnostic()).unwrap();
        assert_eq!(value["code"], "RUSTIFY_REQUEST_001");
        assert_eq!(value["context"]["field"], "name");
    }
}
