use crate::{Error, Result};
use bytes::Bytes;
use http::{
    HeaderMap, StatusCode,
    header::{CONTENT_TYPE, HeaderName, HeaderValue},
};
use serde::Serialize;

pub type Response = http::Response<Bytes>;

#[derive(Debug, Default)]
pub struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    contracts: Option<std::sync::Arc<crate::schema::Contracts>>,
}
impl Reply {
    pub fn new() -> Self {
        Self::default()
    }
    pub(crate) fn with_contracts(contracts: std::sync::Arc<crate::schema::Contracts>) -> Self {
        Self {
            contracts: Some(contracts),
            ..Self::default()
        }
    }
    pub fn status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }
    pub fn header(mut self, name: &str, value: &str) -> Result<Self> {
        let name = HeaderName::try_from(name)
            .map_err(|_| Error::internal("Invalid response header name"))?;
        let value = HeaderValue::try_from(value)
            .map_err(|_| Error::internal("Invalid response header value"))?;
        self.headers.append(name, value);
        Ok(self)
    }
    fn finish(mut self, body: Bytes, content_type: &'static str) -> Result<Response> {
        if self.status.is_informational() || self.status == StatusCode::SWITCHING_PROTOCOLS {
            return Err(Error::internal(
                "Informational responses and upgrades are not supported as final responses",
            ));
        }
        self.headers
            .entry(CONTENT_TYPE)
            .or_insert(HeaderValue::from_static(content_type));
        let mut response = Response::new(body);
        *response.status_mut() = self.status;
        *response.headers_mut() = self.headers;
        Ok(response)
    }
    pub fn json(self, value: impl Serialize) -> Result<Response> {
        if let Some(contracts) = &self.contracts
            && contracts.has_response(self.status)
        {
            let value = serde_json::to_value(value)
                .map_err(|_| Error::internal("JSON response serialization failed"))?;
            contracts.validate_output(self.status, &value)?;
            let body = serde_json::to_vec(&value)
                .map_err(|_| Error::internal("JSON response serialization failed"))?;
            return self.finish(body.into(), "application/json");
        }
        let body = serde_json::to_vec(&value)
            .map_err(|_| Error::internal("JSON response serialization failed"))?;
        self.finish(body.into(), "application/json")
    }
    pub fn text(self, value: impl Into<String>) -> Result<Response> {
        self.finish(value.into().into(), "text/plain; charset=utf-8")
    }
    pub fn html(self, value: impl Into<String>) -> Result<Response> {
        self.finish(value.into().into(), "text/html; charset=utf-8")
    }
    pub fn bytes(self, value: impl Into<Bytes>) -> Result<Response> {
        self.finish(value.into(), "application/octet-stream")
    }
}

pub(crate) fn default_error_response(error: Error) -> Response {
    let body = if error.status().is_server_error() {
        serde_json::json!({"code": "RUSTIFY_INTERNAL_001", "message": "Internal server error"})
    } else {
        serde_json::json!({"code": error.diagnostic().code, "message": error.diagnostic().message})
    };
    let mut response = Response::new(Bytes::from(body.to_string()));
    *response.status_mut() = error.status();
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

/// Convenient decoding for injection results (also works with buffered HTTP responses).
pub trait ResponseExt {
    /// Whether the payload is a stream rather than the buffered body().
    fn is_streaming(&self) -> bool;
    /// Take the stream, or the buffered payload as a single chunk. Consumes it once.
    fn take_body_stream(&mut self) -> crate::BodyStream;
    fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T>;
    fn text(&self) -> Result<&str>;
}
impl ResponseExt for Response {
    fn is_streaming(&self) -> bool {
        crate::body::is_streaming(self)
    }
    fn take_body_stream(&mut self) -> crate::BodyStream {
        crate::body::take_stream(self)
    }
    fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        if self.is_streaming() {
            return Err(Error::internal(
                "Collect streaming response before JSON decoding",
            ));
        }
        serde_json::from_slice(self.body())
            .map_err(|_| Error::internal("Response body is not compatible JSON"))
    }
    fn text(&self) -> Result<&str> {
        if self.is_streaming() {
            return Err(Error::internal(
                "Collect streaming response before text decoding",
            ));
        }
        std::str::from_utf8(self.body()).map_err(|_| Error::internal("Response body is not UTF-8"))
    }
}
