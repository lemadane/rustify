//! Opt-in S3-compatible object storage with lazy file handles and explicit credentials.
use bytes::Bytes;
use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use object_store::{
    Attribute, ObjectMeta, ObjectStore, ObjectStoreExt, PutOptions,
    aws::{AmazonS3, AmazonS3Builder},
    client::ClientOptions,
    path::Path,
    signer::Signer,
};
use rustify_core::{Plugin, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::{future::Future, sync::Arc, time::Duration};

/// Explicit configuration; deliberately does not implement Debug to avoid exposing credentials.
/// Construction never reads environment variables or discovers credentials over the network.
#[derive(Clone)]
pub struct S3Config {
    pub bucket: String,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    /// Service endpoint (without bucket for path-style requests).
    pub endpoint: Option<String>,
    pub virtual_hosted_style: bool,
    /// Explicitly opt into plaintext HTTP, for example for local MinIO.
    pub allow_http: bool,
    /// Maximum buffered download and upload size; defaults to 8 MiB.
    pub max_object_bytes: usize,
    /// Overall operation timeout, including retries and body consumption.
    pub timeout: Duration,
}
impl S3Config {
    pub fn new(
        bucket: impl Into<String>,
        region: impl Into<String>,
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
    ) -> Self {
        Self {
            bucket: bucket.into(),
            region: region.into(),
            access_key_id: access_key_id.into(),
            secret_access_key: secret_access_key.into(),
            session_token: None,
            endpoint: None,
            virtual_hosted_style: false,
            allow_http: false,
            max_object_bytes: 8 * 1024 * 1024,
            timeout: Duration::from_secs(30),
        }
    }
}

/// A configured bucket. Clones share the HTTP connection pool; no worker tasks are spawned.
#[derive(Clone)]
pub struct S3Client {
    store: Arc<AmazonS3>,
    max_object_bytes: usize,
    timeout: Duration,
}
/// A lazy object reference; creating one performs no I/O.
#[derive(Clone)]
pub struct S3File {
    client: S3Client,
    path: Path,
}
/// Metadata returned by HEAD and listing. ETags are opaque, not guaranteed checksums.
#[derive(Clone, Debug)]
pub struct S3Metadata {
    pub key: String,
    pub size: u64,
    pub etag: Option<String>,
    pub last_modified: String,
}
impl From<ObjectMeta> for S3Metadata {
    fn from(meta: ObjectMeta) -> Self {
        Self {
            key: meta.location.to_string(),
            size: meta.size,
            etag: meta.e_tag,
            last_modified: meta.last_modified.to_rfc3339(),
        }
    }
}
/// Operations supported by presigned URLs.
#[derive(Clone, Copy, Debug)]
pub enum S3Method {
    Get,
    Put,
    Head,
    Delete,
}
impl S3Client {
    /// Validate and construct a client without network I/O or implicit credential lookup.
    pub fn new(config: S3Config) -> Result<Self> {
        if !(3..=63).contains(&config.bucket.len())
            || !config
                .bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
            || !config.bucket.as_bytes()[0].is_ascii_alphanumeric()
            || !config.bucket.as_bytes()[config.bucket.len() - 1].is_ascii_alphanumeric()
            || config.region.is_empty()
            || !config
                .region
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || config.access_key_id.is_empty()
            || config.secret_access_key.is_empty()
            || config.session_token.as_ref().is_some_and(|s| s.is_empty())
            || config.max_object_bytes == 0
            || config.timeout.is_zero()
            || config.timeout > Duration::from_secs(86400)
        {
            return Err(invalid());
        }
        if let Some(endpoint) = &config.endpoint {
            let url = url::Url::parse(endpoint).map_err(|_| invalid())?;
            if !(url.scheme() == "https" || (url.scheme() == "http" && config.allow_http))
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err(invalid());
            }
        }
        let mut builder = AmazonS3Builder::new()
            .with_bucket_name(config.bucket)
            .with_region(config.region)
            .with_access_key_id(config.access_key_id)
            .with_secret_access_key(config.secret_access_key)
            .with_virtual_hosted_style_request(config.virtual_hosted_style)
            .with_disable_bulk_delete(true)
            .with_client_options(
                ClientOptions::new()
                    .with_allow_http(config.allow_http)
                    .with_timeout(config.timeout),
            );
        if let Some(endpoint) = config.endpoint {
            builder = builder.with_endpoint(endpoint);
        }
        if let Some(token) = config.session_token {
            builder = builder.with_token(token);
        }
        Ok(Self {
            store: Arc::new(builder.build().map_err(|_| invalid())?),
            max_object_bytes: config.max_object_bytes,
            timeout: config.timeout,
        })
    }
    pub fn file(&self, key: &str) -> Result<S3File> {
        Ok(S3File {
            client: self.clone(),
            path: key_path(key)?,
        })
    }
    /// Lazily list a directory-like prefix, fetching pages on demand. None lists the bucket.
    /// Each stream poll has an operation timeout; dropping the stream cancels local work.
    /// This is a path-segment prefix, so `photos` does not match `photos-old`.
    pub fn list(&self, prefix: Option<&str>) -> Result<BoxStream<'static, Result<S3Metadata>>> {
        let prefix = prefix.map(key_path).transpose()?;
        let stream = self.store.list(prefix.as_ref());
        let timeout = self.timeout;
        Ok(
            futures_util::stream::try_unfold(stream, move |mut stream| async move {
                match bounded(timeout, async {
                    stream.try_next().await.map_err(storage_error)
                })
                .await?
                {
                    Some(meta) => Ok(Some((meta.into(), stream))),
                    None => Ok(None),
                }
            })
            .boxed(),
        )
    }
}
impl S3File {
    pub fn key(&self) -> &str {
        self.path.as_ref()
    }

    pub async fn bytes(&self) -> Result<Bytes> {
        bounded(self.client.timeout, async {
            let result = self
                .client
                .store
                .get(&self.path)
                .await
                .map_err(storage_error)?;
            if result.meta.size > self.client.max_object_bytes as u64 {
                return Err(too_large());
            }
            let mut stream = result.into_stream();
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.try_next().await.map_err(storage_error)? {
                if chunk.len() > self.client.max_object_bytes.saturating_sub(bytes.len()) {
                    return Err(too_large());
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes.into())
        })
        .await
    }
    pub async fn text(&self) -> Result<String> {
        String::from_utf8(self.bytes().await?.to_vec()).map_err(|_| encoding_error())
    }
    pub async fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.bytes().await?).map_err(|_| encoding_error())
    }
    /// Buffered, single-object PUT. Replaces an existing object at this key.
    pub async fn write(&self, bytes: impl Into<Bytes>, content_type: Option<&str>) -> Result<()> {
        let bytes = bytes.into();
        if bytes.len() > self.client.max_object_bytes {
            return Err(too_large());
        }
        let mut options = PutOptions::default();
        if let Some(content_type) = content_type {
            if content_type.is_empty()
                || content_type.len() > 1024
                || http::HeaderValue::from_str(content_type).is_err()
            {
                return Err(invalid());
            }
            options
                .attributes
                .insert(Attribute::ContentType, content_type.to_owned().into());
        }
        bounded(self.client.timeout, async {
            self.client
                .store
                .put_opts(&self.path, bytes.into(), options)
                .await
                .map_err(storage_error)?;
            Ok(())
        })
        .await
    }
    pub async fn write_json<T: Serialize + ?Sized>(&self, value: &T) -> Result<()> {
        // Bound serialization as well as the eventual upload.
        let mut writer = LimitedWriter {
            bytes: Vec::new(),
            limit: self.client.max_object_bytes,
            exceeded: false,
        };
        if serde_json::to_writer(&mut writer, value).is_err() {
            return Err(if writer.exceeded {
                too_large()
            } else {
                encoding_error()
            });
        }
        self.write(writer.bytes, Some("application/json")).await
    }
    pub async fn stat(&self) -> Result<S3Metadata> {
        bounded(self.client.timeout, async {
            self.client
                .store
                .head(&self.path)
                .await
                .map(Into::into)
                .map_err(storage_error)
        })
        .await
    }
    /// Only a confirmed not-found response returns false; authorization and service errors propagate.
    pub async fn exists(&self) -> Result<bool> {
        bounded(self.client.timeout, async {
            match self.client.store.head(&self.path).await {
                Ok(_) => Ok(true),
                Err(object_store::Error::NotFound { .. }) => Ok(false),
                Err(error) => Err(storage_error(error)),
            }
        })
        .await
    }
    pub async fn delete(&self) -> Result<()> {
        bounded(self.client.timeout, async {
            self.client
                .store
                .delete(&self.path)
                .await
                .map_err(storage_error)
        })
        .await
    }
    /// Signs locally with explicit credentials. Treat the returned URL as a bearer credential.
    /// Expiry must be 1 second through 7 days; session credentials may expire earlier.
    pub async fn presign(&self, method: S3Method, expires: Duration) -> Result<String> {
        if expires < Duration::from_secs(1) || expires > Duration::from_secs(7 * 86400) {
            return Err(invalid());
        }
        let method = match method {
            S3Method::Get => http::Method::GET,
            S3Method::Put => http::Method::PUT,
            S3Method::Head => http::Method::HEAD,
            S3Method::Delete => http::Method::DELETE,
        };
        self.client
            .store
            .signed_url(method, &self.path, expires)
            .await
            .map(|url| url.to_string())
            .map_err(storage_error)
    }
}
/// Install a bucket in this plugin scope. Use sibling scopes for independent buckets.
pub fn s3(plugin: &mut Plugin<'_>, client: S3Client) -> Result<()> {
    if plugin.state::<S3Client>().is_some() {
        return Err(invalid());
    }
    plugin.decorate(client);
    Ok(())
}
fn key_path(key: &str) -> Result<Path> {
    if key.is_empty() || key.len() > 1024 {
        return Err(invalid());
    }
    let path = Path::parse(key).map_err(|_| invalid())?;
    // Reject normalization: never silently address a different object.
    if path.as_ref() != key {
        return Err(invalid());
    }
    Ok(path)
}
async fn bounded<T>(timeout: Duration, future: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(timeout, future)
        .await
        .map_err(|_| super::error("RUSTIFY_S3_005", "S3 operation timed out"))?
}
fn invalid() -> rustify_core::Error {
    super::error(
        "RUSTIFY_S3_001",
        "Invalid S3 configuration, key, options, or duplicate registration",
    )
}
fn too_large() -> rustify_core::Error {
    super::error("RUSTIFY_S3_004", "S3 object exceeds configured byte limit")
}
fn encoding_error() -> rustify_core::Error {
    super::error("RUSTIFY_S3_006", "Invalid S3 text or JSON encoding")
}
fn storage_error(error: object_store::Error) -> rustify_core::Error {
    if matches!(error, object_store::Error::NotFound { .. }) {
        rustify_core::Error::new(
            rustify_core::StatusCode::NOT_FOUND,
            "RUSTIFY_S3_003",
            "S3 object not found",
            "Check object existence and access permissions.",
        )
    } else {
        // Backend errors may contain endpoints, keys, signed URLs, or response bodies.
        super::error("RUSTIFY_S3_002", "S3 operation failed")
    }
}
struct LimitedWriter {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}
impl std::io::Write for LimitedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            self.exceeded = true;
            return Err(std::io::Error::other("S3 JSON size limit exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
