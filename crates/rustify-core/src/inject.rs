use crate::{Error, Response, Result, Rustify};
use bytes::Bytes;
use http::Method;
use http_body_util::Full;
use serde::Serialize;

/// In-process requests run the same bounded dispatcher as the HTTP server.
pub struct Injection<'app> {
    app: &'app Rustify,
    builder: http::request::Builder,
    body: Result<Bytes>,
    response_limit: usize,
}
impl<'app> Injection<'app> {
    pub(crate) fn new(app: &'app Rustify) -> Self {
        Self {
            app,
            builder: http::Request::builder().uri("/"),
            body: Ok(Bytes::new()),
            response_limit: app.config.body_limit,
        }
    }
    /// Supply a simulated direct peer for network-policy tests.
    pub fn peer_addr(mut self, address: std::net::SocketAddr) -> Self {
        self.builder = self.builder.extension(crate::request::PeerAddr(address));
        self
    }
    pub fn method(mut self, method: Method) -> Self {
        self.builder = self.builder.method(method);
        self
    }
    pub fn uri(mut self, uri: &str) -> Self {
        self.builder = self.builder.uri(uri);
        self
    }
    pub fn get(self, uri: &str) -> Self {
        self.method(Method::GET).uri(uri)
    }
    pub fn post(self, uri: &str) -> Self {
        self.method(Method::POST).uri(uri)
    }
    pub fn put(self, uri: &str) -> Self {
        self.method(Method::PUT).uri(uri)
    }
    pub fn patch(self, uri: &str) -> Self {
        self.method(Method::PATCH).uri(uri)
    }
    pub fn delete(self, uri: &str) -> Self {
        self.method(Method::DELETE).uri(uri)
    }
    pub fn head(self, uri: &str) -> Self {
        self.method(Method::HEAD).uri(uri)
    }
    pub fn options(self, uri: &str) -> Self {
        self.method(Method::OPTIONS).uri(uri)
    }
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.builder = self.builder.header(name, value);
        self
    }
    pub fn body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = Ok(body.into());
        self
    }
    pub fn json(mut self, value: impl Serialize) -> Self {
        self.builder = self
            .builder
            .header(http::header::CONTENT_TYPE, "application/json");
        self.body = serde_json::to_vec(&value)
            .map(Bytes::from)
            .map_err(|_| Error::bad_request("Injection JSON serialization failed"));
        self
    }
    /// Maximum collected streaming response size (defaults to Config::body_limit).
    pub fn response_limit(mut self, bytes: usize) -> Self {
        self.response_limit = bytes;
        self
    }
    /// Collect a finite response stream under a size bound and request_timeout budget.
    pub async fn send(self) -> Result<Response> {
        use futures_util::{FutureExt, StreamExt};
        let limit = self.response_limit;
        let timeout = self.app.config.request_timeout;
        let mut response = self.send_stream().await?;
        if crate::body::is_streaming(&response) {
            let stream = crate::body::take_stream(&mut response);
            let collect = async {
                let mut stream = stream;
                let mut bytes = bytes::BytesMut::new();
                while let Some(chunk) = stream.next().await {
                    let chunk = chunk?;
                    if chunk.len() > limit.saturating_sub(bytes.len()) {
                        return Err(Error::body_limit());
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(bytes.freeze())
            };
            *response.body_mut() = tokio::time::timeout(
                timeout,
                std::panic::AssertUnwindSafe(collect).catch_unwind(),
            )
            .await
            .map_err(|_| Error::timeout())?
            .map_err(|_| Error::internal("Response stream panicked"))??;
        }
        Ok(response)
    }
    /// Return without collecting streaming output. Injection does not simulate upgrades or transport hooks.
    pub async fn send_stream(self) -> Result<Response> {
        self.app.validate()?;
        let request = self
            .builder
            .body(Full::new(self.body?))
            .map_err(|_| Error::bad_request("Invalid injection URI or header"))?;
        Ok(self.app.dispatch(request).await)
    }
}
