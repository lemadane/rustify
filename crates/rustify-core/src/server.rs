use crate::{ApplicationHook, Result, Rustify};
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{convert::Infallible, future::Future, sync::Arc};
use tokio::{
    net::{TcpListener, ToSocketAddrs},
    sync::{Semaphore, watch},
    task::JoinSet,
};

impl Rustify {
    /// Serve HTTP/1.1 (and HTTP/2 with its feature) until Ctrl-C/Unix SIGTERM, then drain.
    pub async fn listen(self, address: impl ToSocketAddrs) -> Result<()> {
        let listener = TcpListener::bind(address).await?;
        self.serve(listener, shutdown_signal()).await
    }
    /// Serve an existing listener with an application-owned shutdown future.
    /// Shutdown stops acceptance, disables keep-alive and drains in-flight requests.
    /// At the deadline remaining connection tasks are cancelled and joined.
    pub async fn serve(
        self,
        listener: TcpListener,
        shutdown: impl Future<Output = ()>,
    ) -> Result<()> {
        self.serve_transport(listener, shutdown, Security::Plain)
            .await
    }
    #[cfg(feature = "tls")]
    pub async fn listen_tls(
        self,
        address: impl ToSocketAddrs,
        tls: crate::TlsConfig,
    ) -> Result<()> {
        self.serve_tls(TcpListener::bind(address).await?, tls, shutdown_signal())
            .await
    }
    #[cfg(feature = "tls")]
    pub async fn serve_tls(
        self,
        listener: TcpListener,
        tls: crate::TlsConfig,
        shutdown: impl Future<Output = ()>,
    ) -> Result<()> {
        self.serve_transport(listener, shutdown, Security::Tls(tls))
            .await
    }
    async fn serve_transport(
        self,
        listener: TcpListener,
        shutdown: impl Future<Output = ()>,
        security: Security,
    ) -> Result<()> {
        self.validate()?;
        let address = listener.local_addr()?;
        let startup = async {
            self.application_hooks(ApplicationHook::OnReady, Some(address))
                .await?;
            self.application_hooks(ApplicationHook::OnListen, Some(address))
                .await
        }
        .await;
        if let Err(error) = startup {
            drop(listener);
            let _ = self.close_hooks(Some(address)).await;
            return Err(error);
        }
        tracing::info!(address = %listener.local_addr()?, "Rustify listening");
        let app = Arc::new(self);
        let permits = Arc::new(Semaphore::new(app.config.max_connections));
        let (stop_sender, stop_receiver) = watch::channel(false);
        let mut connections = JoinSet::new();
        let protocol_tasks = crate::transport::TaskGroup::default();
        tokio::pin!(shutdown);
        let accept_result: Result<()> = loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => break Ok(()),
                Some(result) = connections.join_next(), if !connections.is_empty() => {
                    if result.is_err() { tracing::warn!("connection task failed"); }
                }
                accepted = async {
                    let permit = Arc::clone(&permits).acquire_owned().await.expect("connection semaphore remains open");
                    listener.accept().await.map(|(stream, peer)| (stream, peer, permit))
                } => {
                    let (stream, peer, permit) = match accepted { Ok(accepted) => accepted, Err(error) => break Err(error.into()) };
                    let app = Arc::clone(&app);
                    let stop = stop_receiver.clone();
                    let security = security.clone();
                    let protocol_tasks = protocol_tasks.clone();
                    connections.spawn(async move {
                        let _permit = permit;
                        match security {
                            Security::Plain => app.connection(stream, peer, stop, Protocol::Auto, protocol_tasks).await,
                            #[cfg(feature = "tls")]
                            Security::Tls(config) => {
                                let acceptor = tokio_rustls::TlsAcceptor::from(config.0);
                                let mut handshake_stop = stop.clone();
                                let handshake = tokio::select! {
                                    biased;
                                    _ = async { if !*handshake_stop.borrow() { let _ = handshake_stop.changed().await; } } => return,
                                    result = tokio::time::timeout(app.config.tls_handshake_timeout, acceptor.accept(stream)) => result,
                                };
                                if let Ok(Ok(stream)) = handshake {
                                    let protocol = match stream.get_ref().1.alpn_protocol() {
                                        #[cfg(feature = "http2")]
                                        Some(b"h2") => Protocol::Http2,
                                        _ => Protocol::Http1,
                                    };
                                    app.connection(stream, peer, stop, protocol, protocol_tasks).await;
                                } else { tracing::debug!("TLS handshake failed or timed out"); }
                            }
                        }
                    });
                }
            }
        };
        drop(listener);
        let _ = stop_sender.send(true);
        if tokio::time::timeout(app.config.shutdown_timeout, async {
            while connections.join_next().await.is_some() {}
        })
        .await
        .is_err()
        {
            tracing::warn!("graceful shutdown deadline reached; cancelling remaining connections");
            connections.abort_all();
            while connections.join_next().await.is_some() {}
        }
        protocol_tasks.finish().await;
        tracing::info!("Rustify stopped");
        let close_result = app.close_hooks(Some(address)).await;
        accept_result.and(close_result)
    }
    async fn connection<T>(
        self: Arc<Self>,
        io: T,
        peer: std::net::SocketAddr,
        mut stop: watch::Receiver<bool>,
        protocol: Protocol,
        protocol_tasks: crate::transport::TaskGroup,
    ) where
        T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        #[cfg(feature = "websocket")]
        let upgrades = Arc::new(std::sync::Mutex::new(None));
        #[cfg(feature = "websocket")]
        let upgrade_tasks = upgrades.clone();
        #[cfg(feature = "websocket")]
        let upgrade_stop = stop.clone();
        let service_app = self.clone();
        let service = service_fn(move |mut request: http::Request<hyper::body::Incoming>| {
            request
                .extensions_mut()
                .insert(crate::request::PeerAddr(peer));
            request
                .extensions_mut()
                .insert(crate::transport::NetworkRequest);
            let app = service_app.clone();
            #[cfg(feature = "websocket")]
            let upgrades = upgrade_tasks.clone();
            #[cfg(feature = "websocket")]
            let stop = upgrade_stop.clone();
            async move {
                let response = app.dispatch(request).await;
                #[cfg(feature = "websocket")]
                let response = {
                    let mut response = response;
                    crate::websocket::launch(&mut response, &upgrades, stop);
                    response
                };
                Ok::<_, Infallible>(crate::transport::NetworkBody::response(
                    response,
                    app.config.stream_idle_timeout,
                ))
            }
        });
        let io = TokioIo::new(crate::transport::TimedIo::new(
            io,
            self.config.transport_idle_timeout,
            self.config.header_timeout,
        ));
        #[cfg(feature = "http2")]
        let mut builder = {
            let builder = hyper_util::server::conn::auto::Builder::new(protocol_tasks);
            match protocol {
                Protocol::Auto => builder,
                #[cfg(feature = "tls")]
                Protocol::Http1 => builder.http1_only(),
                #[cfg(feature = "tls")]
                Protocol::Http2 => builder.http2_only(),
            }
        };
        #[cfg(feature = "http2")]
        {
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(self.config.header_timeout)
                .max_buf_size(32 * 1024);
            builder
                .http2()
                .timer(TokioTimer::new())
                .max_concurrent_streams(self.config.max_http2_streams)
                .max_header_list_size(32 * 1024);
        }
        #[cfg(not(feature = "http2"))]
        let mut builder = {
            let _ = (protocol, protocol_tasks);
            hyper::server::conn::http1::Builder::new()
        };
        #[cfg(not(feature = "http2"))]
        builder
            .timer(TokioTimer::new())
            .header_read_timeout(self.config.header_timeout)
            .max_buf_size(32 * 1024);
        #[cfg(feature = "http2")]
        let connection = builder.serve_connection_with_upgrades(io, service);
        #[cfg(not(feature = "http2"))]
        let connection = builder.serve_connection(io, service).with_upgrades();
        tokio::pin!(connection);
        tokio::select! {
            result = &mut connection => if result.is_err() { tracing::debug!("HTTP connection ended with protocol or transport error"); },
            _ = async { if !*stop.borrow() { let _ = stop.changed().await; } } => {
                connection.as_mut().graceful_shutdown();
                if connection.await.is_err() { tracing::debug!("HTTP connection closed during shutdown"); }
            }
        }
        #[cfg(feature = "websocket")]
        {
            let upgrade = upgrades
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            if let Some(upgrade) = upgrade {
                upgrade.await;
            }
        }
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[derive(Clone)]
enum Security {
    Plain,
    #[cfg(feature = "tls")]
    Tls(crate::TlsConfig),
}
enum Protocol {
    Auto,
    #[cfg(feature = "tls")]
    Http1,
    #[cfg(all(feature = "tls", feature = "http2"))]
    Http2,
}
