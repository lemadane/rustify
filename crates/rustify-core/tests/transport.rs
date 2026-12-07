use futures_util::{StreamExt, stream};
use rustify_core::*;
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Notify, oneshot},
    task::JoinHandle,
};

async fn start(app: Rustify) -> (SocketAddr, oneshot::Sender<()>, JoinHandle<Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(app.serve(listener, async {
        let _ = stopped.await;
    }));
    (address, stop, server)
}
async fn stop(sender: oneshot::Sender<()>, server: JoinHandle<Result<()>>) {
    sender.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
async fn exchange(address: SocketAddr, raw: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut output = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut output))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8(output).unwrap()
}
#[tokio::test]
async fn streaming_and_sse_injection_are_explicit_bounded_and_head_safe() {
    let mut app = Rustify::new();
    app.get("/stream", async |_, reply| {
        reply.stream(stream::iter([
            Ok(Bytes::from_static(b"one")),
            Ok(Bytes::from_static(b"two")),
        ]))
    })
    .unwrap();
    app.get("/sse", async |_, reply| {
        reply.sse(stream::iter([
            Ok(SseEvent::new("a\r\nb\rc")
                .id("42")?
                .event("tick")?
                .retry(1000)),
            Ok(SseEvent::comment("ping")),
        ]))
    })
    .unwrap();
    app.get("/empty", async |_, reply| {
        reply
            .status(StatusCode::NO_CONTENT)
            .stream(stream::pending())
    })
    .unwrap();
    let raw = app.inject().get("/stream").send_stream().await.unwrap();
    assert!(raw.is_streaming());
    assert!(!raw.headers().contains_key("content-length"));
    assert!(raw.text().is_err());
    let mut raw = raw;
    let mut chunks = raw.take_body_stream();
    assert_eq!(chunks.next().await.unwrap().unwrap(), "one");
    assert_eq!(chunks.next().await.unwrap().unwrap(), "two");
    assert!(chunks.next().await.is_none());
    assert_eq!(
        app.inject().get("/stream").send().await.unwrap().body(),
        "onetwo"
    );
    assert_eq!(
        app.inject()
            .get("/stream")
            .response_limit(5)
            .send()
            .await
            .unwrap_err()
            .status(),
        413
    );
    let sse = app.inject().get("/sse").send().await.unwrap();
    assert_eq!(
        sse.headers()["content-type"],
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(
        sse.text().unwrap(),
        "event: tick\nid: 42\nretry: 1000\ndata: a\ndata: b\ndata: c\n\n: ping\n\n"
    );
    assert!(SseEvent::new("").id("x\ndata:evil").is_err());
    assert!(SseEvent::new("").event("x\0").is_err());
    let head = app.inject().head("/stream").send().await.unwrap();
    assert!(head.body().is_empty() && !head.is_streaming());
    assert!(!head.headers().contains_key("content-length"));
    assert_eq!(
        app.inject().get("/empty").send().await.unwrap().status(),
        204
    );
}
#[tokio::test]
async fn streamed_input_limits_and_contracts_cannot_be_bypassed() {
    let mut app = Rustify::with_config(Config {
        body_limit: 4,
        ..Config::default()
    })
    .unwrap();
    app.route(
        Route::new(
            Method::POST,
            "/",
            async |mut request: Request, reply: Reply| {
                let mut stream = request.take_body_stream()?;
                let mut size = 0;
                while let Some(chunk) = stream.next().await {
                    size += chunk?.len();
                }
                reply.json(size)
            },
        )
        .stream_body(),
    )
    .unwrap();
    assert_eq!(
        app.inject()
            .post("/")
            .body("abcd")
            .send()
            .await
            .unwrap()
            .json::<usize>()
            .unwrap(),
        4
    );
    assert_eq!(
        app.inject()
            .post("/")
            .body("abcde")
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    assert!(
        app.route(
            Route::new(Method::POST, "/bad", async |_, reply: Reply| reply
                .text("bad"))
            .stream_body()
            .body_schema(json!({}))
        )
        .is_err()
    );
    app.route(
        Route::new(Method::GET, "/output", async |_, reply: Reply| {
            reply
                .header("content-type", "application/json")?
                .stream(stream::iter([Ok(Bytes::from_static(b"{}"))]))
        })
        .response_schema(json!({})),
    )
    .unwrap();
    assert_eq!(
        app.inject().get("/output").send().await.unwrap().status(),
        500
    );
    let (address, shutdown, server) = start(app).await;
    let result = exchange(address, "POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n2\r\ncd\r\n0\r\n\r\n").await;
    assert!(result.starts_with("HTTP/1.1 200") && result.ends_with('4'));
    let result = exchange(address, "POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n").await;
    assert!(result.starts_with("HTTP/1.1 413"));
    stop(shutdown, server).await;
}
#[tokio::test]
async fn streaming_response_errors_deadlines_and_transport_events() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut app = Rustify::with_config(Config {
        stream_idle_timeout: Duration::from_millis(40),
        request_timeout: Duration::from_millis(40),
        ..Config::default()
    })
    .unwrap();
    let observed = events.clone();
    app.on_transport(move |_, event| observed.lock().unwrap().push(event));
    app.get("/ok", async |_, reply| {
        reply.stream(stream::iter([Ok(Bytes::from_static(b"done"))]))
    })
    .unwrap();
    app.get("/error", async |_, reply| {
        reply.stream(stream::iter([
            Ok(Bytes::from_static(b"first")),
            Err(Error::internal("secret stream error")),
        ]))
    })
    .unwrap();
    app.get("/pending", async |_, reply| {
        reply.stream(
            stream::once(async { Ok(Bytes::from_static(b"first")) }).chain(stream::pending()),
        )
    })
    .unwrap();
    app.get("/panic", async |_, reply| {
        reply.stream(stream::once(async { panic!("test stream panic") }))
    })
    .unwrap();
    assert!(app.inject().get("/error").send().await.is_err());
    assert!(app.inject().get("/panic").send().await.is_err());
    assert_eq!(
        app.inject()
            .get("/pending")
            .send()
            .await
            .unwrap_err()
            .status(),
        408
    );
    assert!(events.lock().unwrap().is_empty());
    let (address, shutdown, server) = start(app).await;
    let ok = exchange(
        address,
        "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(ok.contains("transfer-encoding: chunked") && ok.contains("done"));
    let pending = exchange(
        address,
        "GET /pending HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(pending.contains("first"));
    assert!(!pending.ends_with("0\r\n\r\n"));
    stop(shutdown, server).await;
    let events = events.lock().unwrap();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TransportEvent::BodyComplete))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TransportEvent::ResponseAborted))
    );
}
#[tokio::test]
async fn slow_consumer_applies_backpressure_and_shutdown_drops_stream() {
    let produced = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(Notify::new());
    struct DropNotice(Arc<Notify>);
    impl Drop for DropNotice {
        fn drop(&mut self) {
            self.0.notify_one();
        }
    }
    let mut app = Rustify::with_config(Config {
        shutdown_timeout: Duration::from_millis(50),
        ..Config::default()
    })
    .unwrap();
    let output = produced.clone();
    let notice = dropped.clone();
    app.get("/", move |_, reply| {
        let produced = output.clone();
        let guard = DropNotice(notice.clone());
        async move {
            reply.stream(stream::unfold(
                (produced, guard),
                |(produced, guard)| async move {
                    produced.fetch_add(1, Ordering::SeqCst);
                    Some((Ok(Bytes::from(vec![b'x'; 65536])), (produced, guard)))
                },
            ))
        }
    })
    .unwrap();
    let (address, shutdown, server) = start(app).await;
    let mut client = TcpStream::connect(address).await.unwrap();
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut first = [0; 256];
    tokio::time::timeout(Duration::from_secs(2), client.read(&mut first))
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(produced.load(Ordering::SeqCst) > 0);
    assert!(
        produced.load(Ordering::SeqCst) < 1000,
        "source must not be consumed without socket capacity"
    );
    stop(shutdown, server).await;
    tokio::time::timeout(Duration::from_secs(1), dropped.notified())
        .await
        .unwrap();
}
#[tokio::test]
async fn request_abort_observer_runs_on_connection_loss() {
    let begun = Arc::new(Notify::new());
    let aborted = Arc::new(Notify::new());
    let mut app = Rustify::new();
    let started = begun.clone();
    app.get("/", move |_, _| {
        let begun = started.clone();
        async move {
            begun.notify_one();
            std::future::pending().await
        }
    })
    .unwrap();
    let observe = aborted.clone();
    app.on_transport(move |_, event| {
        if matches!(event, TransportEvent::RequestAborted) {
            observe.notify_one();
        }
    });
    let (address, shutdown, server) = start(app).await;
    let mut client = TcpStream::connect(address).await.unwrap();
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), begun.notified())
        .await
        .unwrap();
    drop(client);
    tokio::time::timeout(Duration::from_secs(2), aborted.notified())
        .await
        .unwrap();
    stop(shutdown, server).await;
}

#[cfg(feature = "multipart")]
#[tokio::test]
async fn multipart_parses_chunks_and_rejects_limits_and_malformed_boundaries() {
    let mut app = Rustify::new();
    app.route(
        Route::new(
            Method::POST,
            "/",
            async |mut request: Request, reply: Reply| {
                let mut multipart = request.multipart(MultipartOptions {
                    max_fields: 1,
                    max_field_bytes: 4,
                    ..MultipartOptions::default()
                })?;
                let mut names = Vec::new();
                while let Some(mut field) = multipart.next_field().await? {
                    names.push(field.name().unwrap_or_default().to_owned());
                    let mut value = Vec::new();
                    while let Some(chunk) = field.chunk().await? {
                        value.extend_from_slice(&chunk);
                    }
                    assert_eq!(value, b"data");
                    assert_eq!(field.file_name(), Some("../untrusted.txt"));
                }
                reply.json(names)
            },
        )
        .stream_body(),
    )
    .unwrap();
    let part = "--BOUNDARY\r\nContent-Disposition: form-data; name=\"file\"; filename=\"../untrusted.txt\"\r\nContent-Type: text/plain\r\n\r\ndata\r\n";
    let body = format!("{part}--BOUNDARY--\r\n");
    assert_eq!(
        app.inject()
            .post("/")
            .header("content-type", "multipart/form-data; boundary=BOUNDARY")
            .body(body.clone())
            .send()
            .await
            .unwrap()
            .json::<Vec<String>>()
            .unwrap(),
        vec!["file"]
    );
    assert_eq!(
        app.inject()
            .post("/")
            .body(body.clone())
            .send()
            .await
            .unwrap()
            .status(),
        415
    );
    assert_eq!(
        app.inject()
            .post("/")
            .header("content-type", "multipart/form-data; boundary=BOUNDARY")
            .body(body.replace("data\r\n", "large\r\n"))
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    assert_eq!(
        app.inject()
            .post("/")
            .header("content-type", "multipart/form-data; boundary=BOUNDARY")
            .body(format!("{part}{part}--BOUNDARY--\r\n"))
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    assert_eq!(
        app.inject()
            .post("/")
            .header("content-type", "multipart/form-data; boundary=WRONG")
            .body(body.clone())
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let (address, shutdown, server) = start(app).await;
    let raw = format!(
        "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Type: multipart/form-data; boundary=BOUNDARY\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
        body.len(),
        body
    );
    let response = exchange(address, &raw).await;
    assert!(response.starts_with("HTTP/1.1 200"));
    stop(shutdown, server).await;
}

#[cfg(feature = "http2")]
#[tokio::test]
async fn http2_prior_knowledge_supports_streaming_and_concurrent_requests() {
    use http_body_util::{BodyExt, Full};
    use hyper_util::rt::{TokioExecutor, TokioIo};
    let mut app = Rustify::new();
    app.get("/", async |_, reply| {
        reply.stream(stream::iter([
            Ok(Bytes::from_static(b"h2")),
            Ok(Bytes::from_static(b"-stream")),
        ]))
    })
    .unwrap();
    let (address, shutdown, server) = start(app).await;
    let (sender, connection) = hyper::client::conn::http2::handshake(
        TokioExecutor::new(),
        TokioIo::new(TcpStream::connect(address).await.unwrap()),
    )
    .await
    .unwrap();
    let connection = tokio::spawn(connection);
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let mut sender = sender.clone();
        tasks.spawn(async move {
            let response = sender
                .send_request(
                    http::Request::builder()
                        .uri("http://localhost/")
                        .body(Full::new(Bytes::new()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.version(), http::Version::HTTP_2);
            assert!(!response.headers().contains_key("transfer-encoding"));
            assert_eq!(
                response.into_body().collect().await.unwrap().to_bytes(),
                "h2-stream"
            );
        });
    }
    while let Some(result) = tasks.join_next().await {
        result.unwrap();
    }
    drop(sender);
    stop(shutdown, server).await;
    connection.await.unwrap().unwrap();
}

#[cfg(feature = "tls")]
#[tokio::test]
async fn tls_validates_certificates_alpn_and_stalled_handshakes() {
    use http_body_util::{BodyExt, Full};
    use hyper_util::rt::TokioIo;
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let tls = TlsConfig::from_pem(
        certified.cert.pem().as_bytes(),
        certified.key_pair.serialize_pem().as_bytes(),
    )
    .unwrap();
    assert!(TlsConfig::from_pem(b"bad", b"bad").is_err());
    let mut app = Rustify::with_config(Config {
        tls_handshake_timeout: Duration::from_millis(150),
        ..Config::default()
    })
    .unwrap();
    app.get("/", async |_, reply| reply.text("secure")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown, stopped) = oneshot::channel();
    let server = tokio::spawn(app.serve_tls(listener, tls, async {
        let _ = stopped.await;
    }));
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certified.cert.der().clone()).unwrap();
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config.clone()));
    let socket = connector
        .connect(
            "localhost".try_into().unwrap(),
            TcpStream::connect(address).await.unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(socket.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(socket))
        .await
        .unwrap();
    let connection = tokio::spawn(connection);
    let response = sender
        .send_request(
            http::Request::builder()
                .uri("/")
                .header("host", "localhost")
                .header("connection", "close")
                .body(Full::new(Bytes::new()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "secure"
    );
    drop(sender);
    connection.await.unwrap().unwrap();
    #[cfg(feature = "http2")]
    {
        config.alpn_protocols = vec![b"h2".to_vec()];
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let socket = connector
            .connect(
                "localhost".try_into().unwrap(),
                TcpStream::connect(address).await.unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(socket.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        let (mut sender, connection) = hyper::client::conn::http2::handshake(
            hyper_util::rt::TokioExecutor::new(),
            TokioIo::new(socket),
        )
        .await
        .unwrap();
        let connection = tokio::spawn(connection);
        let response = sender
            .send_request(
                http::Request::builder()
                    .uri("https://localhost/")
                    .body(Full::new(Bytes::new()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.version(), http::Version::HTTP_2);
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            "secure"
        );
        drop(sender);
        connection.abort();
    }
    let untrusted = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(untrusted));
    assert!(
        connector
            .connect(
                "localhost".try_into().unwrap(),
                TcpStream::connect(address).await.unwrap()
            )
            .await
            .is_err()
    );
    let mut stalled = TcpStream::connect(address).await.unwrap();
    let mut data = [0; 1];
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), stalled.read(&mut data))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    stop(shutdown, server).await;
}

#[cfg(feature = "websocket")]
#[tokio::test]
async fn websocket_echo_subprotocol_limits_and_shutdown_are_tracked() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let closed = Arc::new(Notify::new());
    let mut app = Rustify::with_config(Config {
        shutdown_timeout: Duration::from_millis(100),
        ..Config::default()
    })
    .unwrap();
    let observe = closed.clone();
    app.on_transport(move |_, event| {
        if matches!(event, TransportEvent::WebSocketClosed) {
            observe.notify_one();
        }
    });
    app.get("/ws", async |mut request, _| {
        request.websocket(
            WebSocketOptions {
                max_message_bytes: 32,
                max_frame_bytes: 32,
                protocol: Some("chat".into()),
                ..WebSocketOptions::default()
            },
            async |mut socket| {
                while let Ok(Some(message)) = socket.recv().await {
                    if message.is_close() {
                        let _ = socket.close().await;
                        break;
                    }
                    if (message.is_text() || message.is_binary())
                        && socket.send(message).await.is_err()
                    {
                        break;
                    }
                }
            },
        )
    })
    .unwrap();
    assert_eq!(app.inject().get("/ws").send().await.unwrap().status(), 400);
    let (address, shutdown, server) = start(app).await;
    let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
    request
        .headers_mut()
        .insert("sec-websocket-protocol", "chat".parse().unwrap());
    let (mut socket, response) = tokio_tungstenite::client_async(
        request.clone(),
        TcpStream::connect(address).await.unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), 101);
    assert_eq!(response.headers()["sec-websocket-protocol"], "chat");
    socket
        .send(WebSocketMessage::Text("hello".into()))
        .await
        .unwrap();
    assert_eq!(
        socket.next().await.unwrap().unwrap(),
        WebSocketMessage::Text("hello".into())
    );
    socket
        .send(WebSocketMessage::Text("x".repeat(64).into()))
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap();
    assert!(result.is_none() || result.unwrap().is_err());
    tokio::time::timeout(Duration::from_secs(2), closed.notified())
        .await
        .unwrap();
    let (mut socket, _) =
        tokio_tungstenite::client_async(request, TcpStream::connect(address).await.unwrap())
            .await
            .unwrap();
    stop(shutdown, server).await;
    tokio::time::timeout(Duration::from_secs(2), closed.notified())
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap();
    assert!(result.is_none() || result.unwrap().is_err());
}

#[cfg(feature = "websocket")]
#[tokio::test]
async fn websocket_rejection_and_mutated_handshakes_never_launch_callbacks() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut app = Rustify::new();
    app.register(|plugin| {
        plugin.add_hook(Hook::OnRequest, async |request| {
            if !request.headers().contains_key("authorization") {
                return Err(Error::new(
                    StatusCode::UNAUTHORIZED,
                    "TEST_AUTH",
                    "Denied",
                    "Authenticate",
                ));
            }
            Ok(request.into())
        });
        let calls = calls.clone();
        plugin.get("/ws", move |mut request, _| {
            let calls = calls.clone();
            async move {
                request.websocket(WebSocketOptions::default(), async move |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                })
            }
        })?;
        plugin.on_send(async |_, mut response| {
            if response.status() == StatusCode::SWITCHING_PROTOCOLS {
                response.headers_mut().remove("sec-websocket-accept");
            }
            Ok(response)
        });
        Ok(())
    })
    .unwrap();
    let (address, shutdown, server) = start(app).await;
    let headers = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    assert!(
        exchange(
            address,
            &format!("GET /ws HTTP/1.1\r\nHost: localhost\r\n{headers}\r\n")
        )
        .await
        .starts_with("HTTP/1.1 401")
    );
    let response = exchange(address, &format!("GET /ws HTTP/1.1\r\nHost: localhost\r\nAuthorization: present\r\n{headers}Connection: close\r\n\r\n")).await;
    assert!(response.starts_with("HTTP/1.1 500"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    stop(shutdown, server).await;
}

#[cfg(feature = "http2")]
#[tokio::test]
async fn http2_shutdown_cancels_inflight_handler_and_reports_abort() {
    use http_body_util::Full;
    use hyper_util::rt::{TokioExecutor, TokioIo};
    let begun = Arc::new(Notify::new());
    let dropped = Arc::new(Notify::new());
    let aborted = Arc::new(Notify::new());
    struct Notice(Arc<Notify>);
    impl Drop for Notice {
        fn drop(&mut self) {
            self.0.notify_one();
        }
    }
    let mut app = Rustify::with_config(Config {
        shutdown_timeout: Duration::from_millis(50),
        ..Config::default()
    })
    .unwrap();
    let observe = aborted.clone();
    let closed_notice = dropped.clone();
    app.add_application_hook(ApplicationHook::OnClose, move |_| {
        let notice = closed_notice.clone();
        async move {
            tokio::time::timeout(Duration::from_millis(100), notice.notified())
                .await
                .map_err(|_| Error::internal("HTTP/2 handler outlived close"))?;
            Ok(())
        }
    });
    app.on_transport(move |_, event| {
        if matches!(event, TransportEvent::RequestAborted) {
            observe.notify_one();
        }
    });
    let started = begun.clone();
    let notice = dropped.clone();
    app.get("/", move |_, _| {
        let begun = started.clone();
        let notice = notice.clone();
        async move {
            let _notice = Notice(notice);
            begun.notify_one();
            std::future::pending().await
        }
    })
    .unwrap();
    let (address, shutdown, server) = start(app).await;
    let (mut sender, connection) = hyper::client::conn::http2::handshake(
        TokioExecutor::new(),
        TokioIo::new(TcpStream::connect(address).await.unwrap()),
    )
    .await
    .unwrap();
    let connection = tokio::spawn(connection);
    let sending = tokio::spawn(async move {
        sender
            .send_request(
                http::Request::builder()
                    .uri("http://localhost/")
                    .body(Full::new(Bytes::new()))
                    .unwrap(),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), begun.notified())
        .await
        .unwrap();
    stop(shutdown, server).await;

    tokio::time::timeout(Duration::from_secs(2), aborted.notified())
        .await
        .unwrap();
    sending.abort();
    connection.abort();
}
