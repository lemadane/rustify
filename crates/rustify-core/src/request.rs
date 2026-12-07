use crate::{Error, Result, StatusCode};
use bytes::Bytes;
use http::{HeaderMap, Method, Uri};
use serde::de::DeserializeOwned;
use std::{collections::BTreeMap, sync::Arc};

/// An owned request with a bounded buffered body or an explicitly selected input stream.
pub struct Request {
    pub(crate) parts: http::request::Parts,
    pub(crate) body: Bytes,
    pub(crate) stream: Option<crate::BodyStream>,
    pub(crate) validated_body: Option<serde_json::Value>,
    pub(crate) params: BTreeMap<String, String>,
    pub(crate) context: Arc<crate::HookContext>,
}
impl std::fmt::Debug for Request {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Request")
            .field("method", self.method())
            .field("streaming", &self.stream.is_some())
            .finish_non_exhaustive()
    }
}
impl Request {
    /// Consume streaming input once. Available after PreParsing on stream_body routes.
    pub fn take_body_stream(&mut self) -> Result<crate::BodyStream> {
        self.stream.take().ok_or_else(|| {
            Error::bad_request("No unconsumed request stream; use Route::stream_body")
        })
    }

    /// Request-local state shared with send/error hooks, independent of HTTP Extensions.
    pub fn context(&self) -> &crate::HookContext {
        &self.context
    }
    /// Direct TCP peer only; forwarded headers are never trusted automatically.
    pub fn peer_addr(&self) -> Option<std::net::SocketAddr> {
        self.parts.extensions.get::<PeerAddr>().map(|peer| peer.0)
    }
    pub fn method(&self) -> &Method {
        &self.parts.method
    }
    pub fn uri(&self) -> &Uri {
        &self.parts.uri
    }
    pub fn headers(&self) -> &HeaderMap {
        &self.parts.headers
    }
    /// Request-local typed values, isolated from the application service registry.
    pub fn extensions(&self) -> &http::Extensions {
        &self.parts.extensions
    }
    pub fn extensions_mut(&mut self) -> &mut http::Extensions {
        &mut self.parts.extensions
    }
    pub fn headers_mut(&mut self) -> &mut HeaderMap {
        &mut self.parts.headers
    }
    pub fn body(&self) -> &Bytes {
        &self.body
    }
    pub fn param(&self, name: &str) -> Result<&str> {
        self.params
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| Error::bad_request(format!("Missing path parameter: {name}")))
    }
    /// Form-style query decoding; repeated keys and their order are preserved.
    pub fn query_pairs(&self) -> Vec<(String, String)> {
        form_urlencoded::parse(self.parts.uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect()
    }
    /// Returns the first occurrence of a query parameter.
    pub fn query(&self, name: &str) -> Option<String> {
        self.query_pairs()
            .into_iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
    pub fn state<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.context.state.get::<T>()
    }
    /// Available after body schema validation, without parsing the body again.
    pub fn validated_body(&self) -> Option<&serde_json::Value> {
        self.validated_body.as_ref()
    }
    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        if !crate::schema::is_json_content_type(self.headers()) {
            return Err(Error::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "RUSTIFY_JSON_001",
                "Expected a JSON content type",
                "Set Content-Type to application/json.",
            ));
        }
        serde_json::from_slice(&self.body).map_err(|_| {
            Error::new(
                StatusCode::BAD_REQUEST,
                "RUSTIFY_JSON_002",
                "Invalid JSON request body",
                "Supply JSON matching the handler's request type.",
            )
        })
    }
}

pub(crate) fn decode_param(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'%'
            && (index + 2 >= bytes.len()
                || !bytes[index + 1].is_ascii_hexdigit()
                || !bytes[index + 2].is_ascii_hexdigit())
        {
            return Err(Error::bad_request(
                "Invalid percent encoding in path parameter",
            ));
        }
    }
    percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .map(|value| value.into_owned())
        .map_err(|_| Error::bad_request("Path parameter is not UTF-8"))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PeerAddr(pub std::net::SocketAddr);
