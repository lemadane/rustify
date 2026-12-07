use crate::{Bytes, Error, Request, Result, StatusCode};

/// Limits apply in addition to Config::body_limit. No automatic filesystem writes occur.
#[derive(Clone, Debug)]
pub struct MultipartOptions {
    pub max_fields: usize,
    pub max_field_bytes: u64,
    pub max_total_bytes: u64,
}
impl Default for MultipartOptions {
    fn default() -> Self {
        Self {
            max_fields: 128,
            max_field_bytes: 1024 * 1024,
            max_total_bytes: 1024 * 1024,
        }
    }
}
pub struct Multipart {
    inner: multer::Multipart<'static>,
    remaining: usize,
}
pub struct MultipartField {
    inner: multer::Field<'static>,
}
impl Request {
    /// Parse a streaming route body. Drop releases buffers; application-created files are application-owned.
    pub fn multipart(&mut self, options: MultipartOptions) -> Result<Multipart> {
        if options.max_fields == 0 || options.max_field_bytes == 0 || options.max_total_bytes == 0 {
            return Err(Error::internal("Multipart limits must be positive"));
        }
        let boundary = self
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| multer::parse_boundary(v).ok())
            .ok_or_else(|| {
                Error::new(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "RUSTIFY_MULTIPART_001",
                    "Expected multipart/form-data with a boundary",
                    "Set a valid multipart content type.",
                )
            })?;
        if boundary.is_empty() || boundary.len() > 70 {
            return Err(Error::bad_request("Invalid multipart boundary"));
        }
        let stream = self.take_body_stream()?;
        let constraints = multer::Constraints::new().size_limit(
            multer::SizeLimit::new()
                .whole_stream(options.max_total_bytes)
                .per_field(options.max_field_bytes),
        );
        Ok(Multipart {
            inner: multer::Multipart::with_constraints(stream, boundary, constraints),
            remaining: options.max_fields,
        })
    }
}
impl Multipart {
    /// Consume/drop each field before requesting the next one.
    pub async fn next_field(&mut self) -> Result<Option<MultipartField>> {
        let field = self.inner.next_field().await.map_err(convert)?;
        if field.is_some() {
            if self.remaining == 0 {
                return Err(Error::body_limit());
            }
            self.remaining -= 1;
        }
        Ok(field.map(|inner| MultipartField { inner }))
    }
}
impl MultipartField {
    pub fn name(&self) -> Option<&str> {
        self.inner.name()
    }
    /// Untrusted metadata, never a safe filesystem path.
    pub fn file_name(&self) -> Option<&str> {
        self.inner.file_name()
    }
    pub fn content_type(&self) -> Option<&str> {
        self.inner.content_type().map(|v| v.as_ref())
    }
    pub async fn chunk(&mut self) -> Result<Option<Bytes>> {
        self.inner.chunk().await.map_err(convert)
    }
    /// Collect one field subject to max_field_bytes.
    pub async fn bytes(self) -> Result<Bytes> {
        self.inner.bytes().await.map_err(convert)
    }
}
fn convert(error: multer::Error) -> Error {
    match error {
        multer::Error::FieldSizeExceeded { .. } | multer::Error::StreamSizeExceeded { .. } => {
            Error::body_limit()
        }
        multer::Error::StreamReadFailed(source)
            if source
                .downcast_ref::<Error>()
                .is_some_and(|e| e.status() == StatusCode::PAYLOAD_TOO_LARGE) =>
        {
            Error::body_limit()
        }
        _ => Error::new(
            StatusCode::BAD_REQUEST,
            "RUSTIFY_MULTIPART_001",
            "Invalid multipart input",
            "Check multipart boundaries and field encoding.",
        ),
    }
}
