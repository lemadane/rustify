use crate::{Error, Result};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::sync::Arc;
pub use tokio_rustls::rustls;

/// Rustls configuration with ALPN restricted to compiled HTTP protocols.
#[derive(Clone)]
pub struct TlsConfig(pub(crate) Arc<rustls::ServerConfig>);
impl TlsConfig {
    /// Load a certificate chain and unencrypted private key from PEM bytes.
    pub fn from_pem(certificates: &[u8], key: &[u8]) -> Result<Self> {
        let certificates = CertificateDer::pem_slice_iter(certificates)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| Error::internal("Invalid TLS certificate PEM"))?;
        let key = PrivateKeyDer::from_pem_slice(key)
            .map_err(|_| Error::internal("Invalid or missing TLS private key PEM"))?;
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::internal("TLS protocol configuration failed"))?
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(|_| Error::internal("TLS certificate/key configuration failed"))?;
        #[cfg(feature = "http2")]
        config.alpn_protocols.push(b"h2".to_vec());
        config.alpn_protocols.push(b"http/1.1".to_vec());
        Self::new(config)
    }
    /// Accept custom Rustls policies, including client authentication. HTTP ALPN must be explicit.
    pub fn new(config: rustls::ServerConfig) -> Result<Self> {
        if config.alpn_protocols.is_empty()
            || config.alpn_protocols.iter().any(|protocol| {
                protocol != b"http/1.1" && !(cfg!(feature = "http2") && protocol == b"h2")
            })
        {
            return Err(Error::internal(
                "TLS ALPN must list supported HTTP protocols",
            ));
        }
        Ok(Self(Arc::new(config)))
    }
}
