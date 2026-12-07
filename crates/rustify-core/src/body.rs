use crate::{Bytes, Error, Reply, Response, Result};
use futures_util::{Stream, StreamExt};
use std::{
    pin::Pin,
    sync::{Arc, Mutex},
};

/// A demand-driven byte stream. Dropping it cancels its owned work.
pub type BodyStream = Pin<Box<dyn Stream<Item = Result<Bytes>> + Send + 'static>>;

#[derive(Clone)]
pub(crate) struct Streaming(pub Arc<Mutex<Option<BodyStream>>>);
impl Streaming {
    fn new(stream: BodyStream) -> Self {
        Self(Arc::new(Mutex::new(Some(stream))))
    }
    fn take(self) -> BodyStream {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_else(|| {
                Box::pin(futures_util::stream::once(async {
                    Err(Error::internal("Stream already consumed"))
                }))
            })
    }
}
pub(crate) fn is_streaming(response: &Response) -> bool {
    response.extensions().get::<Streaming>().is_some()
}
pub(crate) fn take_stream(response: &mut Response) -> BodyStream {
    if let Some(stream) = response.extensions_mut().remove::<Streaming>() {
        stream.take()
    } else {
        let bytes = std::mem::take(response.body_mut());
        Box::pin(futures_util::stream::once(async { Ok(bytes) }))
    }
}
pub(crate) fn discard(response: &mut Response) {
    response.extensions_mut().remove::<Streaming>();
}

impl Reply {
    /// Stream bytes with no inferred Content-Length. Stream errors after headers abort the body.
    pub fn stream<S>(self, stream: S) -> Result<Response>
    where
        S: Stream<Item = Result<Bytes>> + Send + 'static,
    {
        let mut response = self.bytes(Bytes::new())?;
        response
            .extensions_mut()
            .insert(Streaming::new(Box::pin(stream)));
        Ok(response)
    }
    /// Server-sent events. Add heartbeat events to the source for long idle periods.
    pub fn sse<S>(self, events: S) -> Result<Response>
    where
        S: Stream<Item = Result<SseEvent>> + Send + 'static,
    {
        let mut response = self.stream(events.map(|event| event.map(|event| event.encode())))?;
        response.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream; charset=utf-8"),
        );
        response
            .headers_mut()
            .entry(http::header::CACHE_CONTROL)
            .or_insert(http::HeaderValue::from_static("no-cache"));
        Ok(response)
    }
}

/// Validated SSE fields. Data newlines become separate `data:` lines.
#[derive(Clone, Debug)]
pub struct SseEvent {
    data: String,
    event: Option<String>,
    id: Option<String>,
    retry: Option<u64>,
    comment: Option<String>,
}
impl SseEvent {
    pub fn new(data: impl Into<String>) -> Self {
        Self {
            data: data.into(),
            event: None,
            id: None,
            retry: None,
            comment: None,
        }
    }
    pub fn event(mut self, event: impl Into<String>) -> Result<Self> {
        let event = event.into();
        validate_field(&event)?;
        self.event = Some(event);
        Ok(self)
    }
    pub fn id(mut self, id: impl Into<String>) -> Result<Self> {
        let id = id.into();
        validate_field(&id)?;
        self.id = Some(id);
        Ok(self)
    }
    pub fn retry(mut self, milliseconds: u64) -> Self {
        self.retry = Some(milliseconds);
        self
    }
    pub fn comment(comment: impl Into<String>) -> Self {
        let mut event = Self::new("");
        event.comment = Some(comment.into());
        event
    }
    fn encode(self) -> Bytes {
        let mut output = String::new();
        if let Some(comment) = self.comment {
            lines(&mut output, ":", &comment);
        } else {
            if let Some(event) = self.event {
                output.push_str(&format!("event: {event}\n"));
            }
            if let Some(id) = self.id {
                output.push_str(&format!("id: {id}\n"));
            }
            if let Some(retry) = self.retry {
                output.push_str(&format!("retry: {retry}\n"));
            }
            lines(&mut output, "data:", &self.data);
        }
        output.push('\n');
        output.into()
    }
}
fn validate_field(value: &str) -> Result<()> {
    if value.contains(['\r', '\n', '\0']) {
        Err(Error::bad_request(
            "SSE event/id cannot contain line breaks or NUL",
        ))
    } else {
        Ok(())
    }
}
fn lines(output: &mut String, prefix: &str, value: &str) {
    for line in value.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        output.push_str(prefix);
        output.push(' ');
        output.push_str(line);
        output.push('\n');
    }
}
