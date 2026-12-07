use crate::{Bytes, Error, HookContext, Response, Rustify};
#[cfg(feature = "websocket")]
use futures_util::FutureExt;
use futures_util::Stream;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Frame, SizeHint};
use std::{
    future::Future,
    panic::AssertUnwindSafe,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Local transport observations, never proof that a remote peer received a response.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportEvent {
    BodyComplete,
    RequestAborted,
    ResponseAborted,
    WebSocketClosed,
}
pub(crate) type Observer = Arc<dyn Fn(HookContext, TransportEvent) + Send + Sync>;
#[derive(Clone, Copy)]
pub(crate) struct NetworkRequest;
pub(crate) struct Guard {
    context: HookContext,
    observers: Vec<Observer>,
    event: TransportEvent,
    active: bool,
}
impl Guard {
    pub(crate) fn new(app: &Rustify, chain: &[usize], context: &HookContext) -> Self {
        Self {
            context: context.clone(),
            observers: chain
                .iter()
                .flat_map(|scope| app.scopes[*scope].transport.iter().cloned())
                .collect(),
            event: TransportEvent::RequestAborted,
            active: true,
        }
    }
    #[cfg(feature = "websocket")]
    pub(crate) fn websocket(mut self) -> Self {
        self.event = TransportEvent::WebSocketClosed;
        self
    }
    pub(crate) fn response(mut self) -> Self {
        self.event = TransportEvent::ResponseAborted;
        self
    }
    pub(crate) fn finish(&mut self, event: TransportEvent) {
        if !self.active {
            return;
        }
        self.active = false;
        for observer in &self.observers {
            if std::panic::catch_unwind(AssertUnwindSafe(|| observer(self.context.clone(), event)))
                .is_err()
            {
                tracing::warn!("transport observer panicked");
            }
        }
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.finish(self.event);
    }
}
#[derive(Clone)]
pub(crate) struct Tracking(Arc<Mutex<Option<Guard>>>);
pub(crate) fn attach(response: &mut Response, guard: Guard) {
    response
        .extensions_mut()
        .insert(Tracking(Arc::new(Mutex::new(Some(guard.response())))));
}
pub(crate) fn take_guard(response: &mut Response) -> Option<Guard> {
    response
        .extensions_mut()
        .remove::<Tracking>()
        .and_then(|tracking| tracking.0.lock().unwrap_or_else(|e| e.into_inner()).take())
}

pub(crate) struct NetworkBody {
    inner: http_body_util::combinators::UnsyncBoxBody<Bytes, Error>,
    guard: Option<Guard>,
    idle: Duration,
    deadline: Pin<Box<tokio::time::Sleep>>,
}
impl NetworkBody {
    pub(crate) fn response(mut response: Response, idle: Duration) -> http::Response<Self> {
        let guard = take_guard(&mut response);
        let inner = if crate::body::is_streaming(&response) {
            let stream = crate::body::take_stream(&mut response);
            http_body_util::StreamBody::new(Frames(stream)).boxed_unsync()
        } else {
            Full::new(std::mem::take(response.body_mut()))
                .map_err(|never| match never {})
                .boxed_unsync()
        };
        let (parts, _) = response.into_parts();
        http::Response::from_parts(
            parts,
            Self {
                inner,
                guard,
                idle,
                deadline: Box::pin(tokio::time::sleep(idle)),
            },
        )
    }
    fn complete(&mut self) {
        if let Some(mut guard) = self.guard.take() {
            guard.finish(TransportEvent::BodyComplete);
        }
    }
}
struct Frames(crate::BodyStream);
impl Stream for Frames {
    type Item = crate::Result<Frame<Bytes>>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match std::panic::catch_unwind(AssertUnwindSafe(|| self.0.as_mut().poll_next(cx))) {
            Ok(value) => value.map(|value| value.map(|value| value.map(Frame::data))),
            Err(_) => Poll::Ready(Some(Err(Error::internal("Response stream panicked")))),
        }
    }
}
impl Body for NetworkBody {
    type Data = Bytes;
    type Error = Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<crate::Result<Frame<Bytes>>>> {
        let result = Pin::new(&mut self.inner).poll_frame(cx);
        match &result {
            Poll::Ready(None) => self.complete(),
            Poll::Ready(Some(Ok(_))) => {
                let next = tokio::time::Instant::now() + self.idle;
                self.deadline.as_mut().reset(next);
                if self.inner.is_end_stream() {
                    self.complete();
                }
            }
            Poll::Ready(Some(Err(_))) => {
                self.guard.take();
            }
            Poll::Pending => {
                if self.deadline.as_mut().poll(cx).is_ready() {
                    self.guard.take();
                    return Poll::Ready(Some(Err(Error::timeout())));
                }
            }
        }
        result
    }
    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}
impl Drop for NetworkBody {
    fn drop(&mut self) {
        if self.inner.is_end_stream() {
            self.complete();
        }
    }
}

/// Bounds idle reads (reset by traffic in either direction) and stalled writes.
pub(crate) struct TimedIo<T> {
    inner: T,
    idle: Duration,
    preface_bytes: usize,
    preface_deadline: Pin<Box<tokio::time::Sleep>>,
    read_deadline: Pin<Box<tokio::time::Sleep>>,
    write_deadline: Option<Pin<Box<tokio::time::Sleep>>>,
}
impl<T> TimedIo<T> {
    pub(crate) fn new(inner: T, idle: Duration, header_timeout: Duration) -> Self {
        Self {
            inner,
            idle,
            preface_bytes: 0,
            preface_deadline: Box::pin(tokio::time::sleep(header_timeout)),
            read_deadline: Box::pin(tokio::time::sleep(idle)),
            write_deadline: None,
        }
    }
    fn active(&mut self) {
        self.read_deadline
            .as_mut()
            .reset(tokio::time::Instant::now() + self.idle);
    }
    fn write_result(
        &mut self,
        result: Poll<std::io::Result<usize>>,
        cx: &mut Context<'_>,
    ) -> Poll<std::io::Result<usize>> {
        if result.is_ready() {
            self.write_deadline = None;
            self.active();
        } else if self
            .write_deadline
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(self.idle)))
            .as_mut()
            .poll(cx)
            .is_ready()
        {
            return Poll::Ready(Err(idle_error()));
        }
        result
    }
}
fn idle_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "Transport idle deadline exceeded",
    )
}
impl<T: AsyncRead + Unpin> AsyncRead for TimedIo<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.preface_bytes < 24 && self.preface_deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(idle_error()));
        }
        let before = buffer.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(cx, buffer);
        self.preface_bytes = self
            .preface_bytes
            .saturating_add(buffer.filled().len() - before)
            .min(24);
        if result.is_ready() {
            self.active();
        } else if self.read_deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(idle_error()));
        }
        result
    }
}
impl<T: AsyncWrite + Unpin> AsyncWrite for TimedIo<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, bytes);
        self.write_result(result, cx)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_flush(cx).map_ok(|_| 0);
        self.write_result(result, cx).map_ok(|_| ())
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_shutdown(cx).map_ok(|_| 0);
        self.write_result(result, cx).map_ok(|_| ())
    }
}

#[cfg(feature = "websocket")]
pub(crate) async fn catch_task(future: impl Future<Output = ()>) {
    if AssertUnwindSafe(future).catch_unwind().await.is_err() {
        tracing::warn!("transport callback panicked");
    }
}

/// Hyper HTTP/2 schedules stream futures through this server-owned executor.
#[derive(Clone, Default)]
pub(crate) struct TaskGroup(Arc<Mutex<tokio::task::JoinSet<()>>>);
#[cfg(feature = "http2")]
impl<F> hyper::rt::Executor<F> for TaskGroup
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    fn execute(&self, future: F) {
        let mut tasks = self.0.lock().unwrap_or_else(|e| e.into_inner());
        while tasks.try_join_next().is_some() {}
        tasks.spawn(async move {
            let _ = future.await;
        });
    }
}
impl TaskGroup {
    pub(crate) async fn finish(&self) {
        let mut tasks = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
}
