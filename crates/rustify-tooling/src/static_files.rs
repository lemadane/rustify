//! Capability-contained, bounded static file responses. No directory listing.
use cap_std::fs::{Dir, OpenOptions};
use http::HeaderMap;
use rustify_core::{Plugin, Reply, Request, Response, Result, StatusCode};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;

#[derive(Clone, Debug)]
pub struct StaticOptions {
    pub max_file_bytes: usize,
    pub max_concurrent_reads: usize,
    pub cache_control: String,
}
impl Default for StaticOptions {
    fn default() -> Self {
        Self {
            max_file_bytes: 8 * 1024 * 1024,
            max_concurrent_reads: 16,
            cache_control: "no-cache".into(),
        }
    }
}
#[derive(Clone)]
pub struct StaticFiles {
    directory: Arc<Dir>,
    options: StaticOptions,
    reads: Arc<Semaphore>,
}
struct FileData {
    bytes: Vec<u8>,
    modified: Option<SystemTime>,
}
impl StaticFiles {
    /// Explicitly open a root capability before registration. Root selection is trusted.
    pub async fn open(root: impl AsRef<Path>, options: StaticOptions) -> Result<Self> {
        if options.max_file_bytes == 0
            || options.max_file_bytes == usize::MAX
            || options.max_concurrent_reads == 0
            || options.max_concurrent_reads > Semaphore::MAX_PERMITS
            || http::HeaderValue::from_str(&options.cache_control).is_err()
        {
            return Err(failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Invalid static file options",
            ));
        }
        let root = root.as_ref().to_owned();
        let directory = tokio::task::spawn_blocking(move || {
            Dir::open_ambient_dir(root, cap_std::ambient_authority())
        })
        .await
        .map_err(|_| failure(StatusCode::INTERNAL_SERVER_ERROR, "Static root task failed"))?
        .map_err(|_| failure(StatusCode::INTERNAL_SERVER_ERROR, "Cannot open static root"))?;
        let reads = Arc::new(Semaphore::new(options.max_concurrent_reads));
        Ok(Self {
            directory: Arc::new(directory),
            options,
            reads,
        })
    }
    /// `path` must already be URL-decoded exactly once, e.g. `request.param("path")`.
    pub async fn respond(&self, request: Request, reply: Reply, path: String) -> Result<Response> {
        if !matches!(
            *request.method(),
            rustify_core::Method::GET | rustify_core::Method::HEAD
        ) {
            return Err(failure(
                StatusCode::METHOD_NOT_ALLOWED,
                "Static files require GET or HEAD",
            ));
        }
        if path.is_empty()
            || path.len() > 4096
            || path.contains(['\\', ':', '\0', '%'])
            || path.chars().any(char::is_control)
            || path
                .split('/')
                .any(|part| part.is_empty() || part.starts_with('.'))
        {
            return Err(failure(StatusCode::NOT_FOUND, "Static file not found"));
        }
        let permit = self.reads.clone().try_acquire_owned().map_err(|_| {
            failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "Static read capacity reached",
            )
        })?;
        let directory = self.directory.clone();
        let max = self.options.max_file_bytes;
        let file_path = path.clone();
        let data = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut options = OpenOptions::new();
            options.read(true);
            // Avoid blocking on a FIFO swapped into an otherwise valid asset path.
            #[cfg(unix)]
            {
                use cap_std::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NONBLOCK);
            }
            let file = directory
                .open_with(file_path, &options)
                .map_err(|_| failure(StatusCode::NOT_FOUND, "Static file not found"))?;
            let metadata = file
                .metadata()
                .map_err(|_| failure(StatusCode::NOT_FOUND, "Static file not found"))?;
            if !metadata.is_file() {
                return Err(failure(StatusCode::NOT_FOUND, "Static file not found"));
            }
            if metadata.len() > max as u64 {
                return Err(failure(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Static file exceeds configured limit",
                ));
            }
            let modified = metadata
                .modified()
                .ok()
                .map(|time| time.into_std())
                .filter(|time| {
                    time.duration_since(UNIX_EPOCH)
                        .is_ok_and(|duration| duration.as_secs() <= 253_402_300_799)
                });
            let mut bytes = Vec::new();
            file.take(max as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| {
                    failure(StatusCode::INTERNAL_SERVER_ERROR, "Static file read failed")
                })?;
            if bytes.len() > max {
                return Err(failure(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Static file exceeds configured limit",
                ));
            }
            Ok(FileData { bytes, modified })
        })
        .await
        .map_err(|_| failure(StatusCode::INTERNAL_SERVER_ERROR, "Static file task failed"))??;
        let etag = format!("\"{:x}\"", Sha256::digest(&data.bytes));
        let mut reply = reply
            .header("etag", &etag)?
            .header("cache-control", &self.options.cache_control)?
            .header("x-content-type-options", "nosniff")?
            .header("accept-ranges", "none")?;
        if let Some(modified) = data.modified {
            reply = reply.header("last-modified", &httpdate::fmt_http_date(modified))?;
        }
        let headers = request.headers();
        let precondition_failed = if headers.contains_key("if-match") {
            !matches_etag(headers, "if-match", &etag, false)
        } else {
            date(headers, "if-unmodified-since")
                .zip(data.modified)
                .is_some_and(|(since, modified)| seconds(modified) > seconds(since))
        };
        if precondition_failed {
            return reply.status(StatusCode::PRECONDITION_FAILED).bytes("");
        }
        let not_modified = if headers.contains_key("if-none-match") {
            matches_etag(headers, "if-none-match", &etag, true)
        } else {
            date(headers, "if-modified-since")
                .zip(data.modified)
                .is_some_and(|(since, modified)| seconds(modified) <= seconds(since))
        };
        if not_modified {
            return reply.status(StatusCode::NOT_MODIFIED).bytes("");
        }
        let mime = mime_guess::from_path(&path).first_or_octet_stream();
        reply
            .header("content-type", mime.as_ref())?
            .bytes(data.bytes)
    }
}
fn date(headers: &HeaderMap, name: &str) -> Option<SystemTime> {
    httpdate::parse_http_date(headers.get(name)?.to_str().ok()?).ok()
}
fn seconds(time: SystemTime) -> Duration {
    Duration::from_secs(
        time.duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
}
fn matches_etag(headers: &HeaderMap, name: &str, etag: &str, weak: bool) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| {
            let value = value.trim();
            value == "*"
                || (if weak {
                    value.strip_prefix("W/").unwrap_or(value)
                } else {
                    value
                }) == etag
        })
}
fn failure(status: StatusCode, message: &'static str) -> rustify_core::Error {
    rustify_core::Error::new(
        status,
        "RUSTIFY_STATIC_001",
        message,
        "Request a regular, visible file within the configured static root and limits.",
    )
}
/// Install one GET catch-all. HEAD uses the core GET fallback. No index fallback.
/// Use a child prefix such as `/assets`; the catch-all parameter is named `path`.
pub fn static_files(plugin: &mut Plugin<'_>, files: StaticFiles) -> Result<()> {
    plugin.get("/{*path}", move |request: Request, reply: Reply| {
        let files = files.clone();
        async move {
            let path = request.param("path")?.to_owned();
            files.respond(request, reply, path).await
        }
    })?;
    Ok(())
}
