use crate::{Error, Request, Response, Result, StatusCode};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        self,
        protocol::{Role, WebSocketConfig},
    },
};
pub use tungstenite::Message as WebSocketMessage;

/// Message/frame limits and per-operation idle timeout. Compression is not enabled.
#[derive(Clone, Debug)]
pub struct WebSocketOptions {
    pub max_message_bytes: usize,
    pub max_frame_bytes: usize,
    pub idle_timeout: Duration,
    pub protocol: Option<String>,
}
impl Default for WebSocketOptions {
    fn default() -> Self {
        Self {
            max_message_bytes: 1024 * 1024,
            max_frame_bytes: 256 * 1024,
            idle_timeout: Duration::from_secs(60),
            protocol: None,
        }
    }
}
pub struct WebSocket {
    socket: WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>,
    idle: Duration,
}
impl WebSocket {
    pub async fn recv(&mut self) -> Result<Option<WebSocketMessage>> {
        tokio::time::timeout(self.idle, self.socket.next())
            .await
            .map_err(|_| Error::timeout())?
            .transpose()
            .map_err(|_| Error::bad_request("WebSocket receive failed"))
    }
    pub async fn send(&mut self, message: WebSocketMessage) -> Result<()> {
        tokio::time::timeout(self.idle, self.socket.send(message))
            .await
            .map_err(|_| Error::timeout())?
            .map_err(|_| Error::internal("WebSocket send failed"))
    }
    pub async fn close(&mut self) -> Result<()> {
        tokio::time::timeout(self.idle, self.socket.close(None))
            .await
            .map_err(|_| Error::timeout())?
            .map_err(|_| Error::internal("WebSocket close failed"))
    }
}
type Callback = Box<dyn FnOnce(WebSocket) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;
struct Upgrade {
    upgrade: hyper::upgrade::OnUpgrade,
    options: WebSocketOptions,
    callback: Callback,
}
#[derive(Clone)]
pub(crate) struct Pending {
    value: Arc<Mutex<Option<Upgrade>>>,
    accept: http::HeaderValue,
    protocol: Option<http::HeaderValue>,
}

impl Request {
    /// HTTP/1.1 upgrade after scoped request hooks. Check Origin/authentication before calling.
    /// The callback starts only after response hooks and handshake validation succeed.
    pub fn websocket<F, Fut>(&mut self, options: WebSocketOptions, callback: F) -> Result<Response>
    where
        F: FnOnce(WebSocket) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        if options.max_frame_bytes == 0
            || options.max_message_bytes == 0
            || options.idle_timeout.is_zero()
        {
            return Err(Error::internal("WebSocket limits must be positive"));
        }
        if self.parts.version != http::Version::HTTP_11 || self.method() != http::Method::GET {
            return Err(Error::bad_request(
                "WebSockets require an HTTP/1.1 GET upgrade",
            ));
        }
        for name in ["sec-websocket-key", "sec-websocket-version", "upgrade"] {
            if self.headers().get_all(name).iter().count() != 1 {
                return Err(Error::bad_request("Invalid WebSocket handshake headers"));
            }
        }
        let key = self.headers()["sec-websocket-key"].as_bytes();
        if base64::engine::general_purpose::STANDARD
            .decode(key)
            .map_or(true, |key| key.len() != 16)
        {
            return Err(Error::bad_request("Invalid WebSocket key"));
        }
        if !self
            .headers()
            .get_all(http::header::CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
        {
            return Err(Error::bad_request("Missing WebSocket Connection upgrade"));
        }
        let mut handshake = http::Request::new(());
        *handshake.method_mut() = self.parts.method.clone();
        *handshake.version_mut() = self.parts.version;
        *handshake.headers_mut() = self.parts.headers.clone();
        let mut response = tungstenite::handshake::server::create_response(&handshake)
            .map_err(|_| Error::bad_request("Invalid WebSocket handshake"))?
            .map(|_| crate::Bytes::new());
        let protocol = if let Some(protocol) = &options.protocol {
            if protocol.is_empty()
                || http::HeaderName::from_bytes(protocol.as_bytes()).is_err()
                || !self
                    .headers()
                    .get_all("sec-websocket-protocol")
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .flat_map(|v| v.split(','))
                    .any(|v| v.trim() == protocol)
            {
                return Err(Error::bad_request(
                    "Selected WebSocket subprotocol was not offered",
                ));
            }
            Some(
                http::HeaderValue::from_str(protocol)
                    .map_err(|_| Error::bad_request("Invalid subprotocol"))?,
            )
        } else {
            None
        };
        if let Some(protocol) = &protocol {
            response
                .headers_mut()
                .insert("sec-websocket-protocol", protocol.clone());
        }
        let upgrade = self
            .parts
            .extensions
            .remove::<hyper::upgrade::OnUpgrade>()
            .ok_or_else(|| {
                Error::bad_request("WebSocket upgrade requires a real HTTP connection")
            })?;
        let pending = Pending {
            accept: response.headers()["sec-websocket-accept"].clone(),
            protocol,
            value: Arc::new(Mutex::new(Some(Upgrade {
                upgrade,
                options,
                callback: Box::new(move |socket| Box::pin(callback(socket))),
            }))),
        };
        response.extensions_mut().insert(pending);
        Ok(response)
    }
}
pub(crate) fn valid_response(response: &Response) -> bool {
    let Some(pending) = response.extensions().get::<Pending>() else {
        return false;
    };
    response.status() == StatusCode::SWITCHING_PROTOCOLS
        && ["sec-websocket-accept", "upgrade", "connection"]
            .iter()
            .all(|name| response.headers().get_all(*name).iter().count() == 1)
        && response
            .headers()
            .get_all("sec-websocket-protocol")
            .iter()
            .count()
            == usize::from(pending.protocol.is_some())
        && !response.headers().contains_key("sec-websocket-extensions")
        && response.body().is_empty()
        && !crate::body::is_streaming(response)
        && response.headers().get("sec-websocket-accept") == Some(&pending.accept)
        && response.headers().get("sec-websocket-protocol") == pending.protocol.as_ref()
        && response
            .headers()
            .get("upgrade")
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        && response
            .headers()
            .get("connection")
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"upgrade"))
        && !response.headers().contains_key("content-length")
        && !response.headers().contains_key("transfer-encoding")
}
pub(crate) type UpgradeSlot = Arc<Mutex<Option<Pin<Box<dyn Future<Output = ()> + Send>>>>>;

pub(crate) fn launch(response: &mut Response, slot: &UpgradeSlot, mut stop: watch::Receiver<bool>) {
    if !valid_response(response) {
        return;
    }
    let pending = response
        .extensions_mut()
        .remove::<Pending>()
        .expect("validated pending upgrade");
    let Some(upgrade) = pending
        .value
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    let mut guard = crate::transport::take_guard(response).map(crate::transport::Guard::websocket);
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::pin(async move {
        let operation = async {
            let upgraded =
                match tokio::time::timeout(upgrade.options.idle_timeout, upgrade.upgrade).await {
                    Ok(Ok(upgraded)) => upgraded,
                    _ => return,
                };
            let config = WebSocketConfig::default()
                .max_message_size(Some(upgrade.options.max_message_bytes))
                .max_frame_size(Some(upgrade.options.max_frame_bytes))
                .write_buffer_size(0)
                .max_write_buffer_size(upgrade.options.max_message_bytes.saturating_add(1024));
            let socket = WebSocketStream::from_raw_socket(
                TokioIo::new(upgraded),
                Role::Server,
                Some(config),
            )
            .await;
            crate::transport::catch_task(async {
                (upgrade.callback)(WebSocket {
                    socket,
                    idle: upgrade.options.idle_timeout,
                })
                .await
            })
            .await;
        };
        tokio::select! {
            biased;
            _ = async { if !*stop.borrow() { let _ = stop.changed().await; } } => {},
            _ = operation => {},
        }
        if let Some(guard) = &mut guard {
            guard.finish(crate::TransportEvent::WebSocketClosed);
        }
    }));
}
