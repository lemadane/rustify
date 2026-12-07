use rustify_core::*;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Notify, oneshot},
    task::JoinHandle,
};

async fn start(app: Rustify) -> (SocketAddr, oneshot::Sender<()>, JoinHandle<Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, receiver) = oneshot::channel();
    let server = tokio::spawn(app.serve(listener, async {
        let _ = receiver.await;
    }));
    (address, sender, server)
}
async fn receive(stream: &mut TcpStream) -> String {
    let mut output = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut output))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8(output).unwrap()
}
async fn exchange(address: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    receive(&mut stream).await
}
async fn stop(sender: oneshot::Sender<()>, server: JoinHandle<Result<()>>) {
    sender.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn http_and_injection_agree_and_chunked_bodies_are_bounded() {
    let mut app = Rustify::with_config(Config {
        body_limit: 4,
        ..Config::default()
    })
    .unwrap();
    app.post("/echo", async |request, reply| {
        reply.bytes(request.body().clone())
    })
    .unwrap();
    app.get("/", async |_, reply| reply.text("hello")).unwrap();
    let expected = app.inject().get("/").send().await.unwrap();
    let (address, shutdown, server) = start(app).await;
    let response = exchange(
        address,
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(response.ends_with(std::str::from_utf8(expected.body()).unwrap()));
    let head = exchange(
        address,
        "HEAD / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(head.to_lowercase().contains("content-length: 5\r\n"));
    assert!(head.ends_with("\r\n\r\n"));
    let chunked = exchange(address, "POST /echo HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n2\r\ncd\r\n0\r\n\r\n").await;
    assert!(chunked.starts_with("HTTP/1.1 200"));
    assert!(chunked.ends_with("abcd"));
    let oversized = exchange(address, "POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n").await;
    assert!(oversized.starts_with("HTTP/1.1 413"));
    let declared = exchange(
        address,
        "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 999\r\n\r\n",
    )
    .await;
    assert!(declared.starts_with("HTTP/1.1 413"));
    stop(shutdown, server).await;
}

#[tokio::test]
async fn slow_body_and_slow_headers_have_deadlines() {
    let config = Config {
        request_timeout: Duration::from_millis(50),
        header_timeout: Duration::from_millis(50),
        ..Config::default()
    };
    let mut app = Rustify::with_config(config).unwrap();
    app.post("/", async |_, reply| reply.text("ok")).unwrap();
    let (address, shutdown, server) = start(app).await;
    let response = exchange(
        address,
        "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 10\r\n\r\na",
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 408"));
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(b"GET / HTTP/1.1\r\nHost:").await.unwrap();
    let response = receive(&mut stream).await;
    // Header errors are handled by Hyper before the framework receives a request.
    assert!(response.is_empty() || response.starts_with("HTTP/1.1 408"));
    stop(shutdown, server).await;
}

#[tokio::test]
async fn shutdown_drains_in_flight_and_closes_keep_alive() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let handler_started = Arc::clone(&started);
    let handler_release = Arc::clone(&release);
    let mut app = Rustify::new();
    app.get("/", move |_, reply| {
        let started = Arc::clone(&handler_started);
        let release = Arc::clone(&handler_release);
        async move {
            started.notify_one();
            release.notified().await;
            reply.text("finished")
        }
    })
    .unwrap();
    let (address, shutdown, server) = start(app).await;
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    shutdown.send(()).unwrap();
    release.notify_one();
    assert!(receive(&mut stream).await.ends_with("finished"));
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn shutdown_deadline_cancels_stuck_handlers() {
    let started = Arc::new(Notify::new());
    let handler_started = Arc::clone(&started);
    let mut app = Rustify::with_config(Config {
        shutdown_timeout: Duration::from_millis(30),
        ..Config::default()
    })
    .unwrap();
    app.get("/", move |_, _| {
        let started = Arc::clone(&handler_started);
        async move {
            started.notify_one();
            std::future::pending::<Result<Response>>().await
        }
    })
    .unwrap();
    let (address, shutdown, server) = start(app).await;
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    stop(shutdown, server).await;
    assert!(receive(&mut stream).await.is_empty());
}

#[tokio::test]
async fn connection_limit_defers_new_work_until_capacity_is_available() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let handler_started = Arc::clone(&started);
    let handler_release = Arc::clone(&release);
    let mut app = Rustify::with_config(Config {
        max_connections: 1,
        ..Config::default()
    })
    .unwrap();
    app.get("/", move |_, reply| {
        let started = Arc::clone(&handler_started);
        let release = Arc::clone(&handler_release);
        async move {
            started.notify_one();
            release.notified().await;
            reply.text("ok")
        }
    })
    .unwrap();
    let (address, shutdown, server) = start(app).await;
    let mut first = TcpStream::connect(address).await.unwrap();
    let request = b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    first.write_all(request).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    let mut second = TcpStream::connect(address).await.unwrap();
    second.write_all(request).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(30), started.notified())
            .await
            .is_err()
    );
    release.notify_one();
    assert!(receive(&mut first).await.ends_with("ok"));
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    release.notify_one();
    assert!(receive(&mut second).await.ends_with("ok"));
    stop(shutdown, server).await;
}

#[tokio::test]
async fn server_hooks_boot_parent_first_and_close_children_first() {
    use std::sync::Mutex;
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut app = Rustify::new();
    app.decorate(String::from("root"));
    for (stage, marker) in [
        (ApplicationHook::OnReady, "root-ready"),
        (ApplicationHook::OnListen, "root-listen"),
        (ApplicationHook::OnClose, "root-close"),
    ] {
        let log = log.clone();
        app.add_application_hook(stage, move |context| {
            let log = log.clone();
            async move {
                assert!(context.address.is_some());
                assert_eq!(context.state::<String>().map(String::as_str), Some("root"));
                log.lock().unwrap().push(marker);
                Ok(())
            }
        });
    }
    app.register_with(PluginOptions::new("child"), |plugin| {
        plugin.decorate(String::from("child"));
        for (stage, marker) in [
            (ApplicationHook::OnReady, "child-ready"),
            (ApplicationHook::OnListen, "child-listen"),
            (ApplicationHook::OnClose, "child-close"),
        ] {
            let log = log.clone();
            plugin.add_application_hook(stage, move |context| {
                let log = log.clone();
                async move {
                    assert_eq!(context.state::<String>().map(String::as_str), Some("child"));
                    log.lock().unwrap().push(marker);
                    Ok(())
                }
            });
        }
        plugin.get("/", async |_, reply| reply.text("ok"))?;
        Ok(())
    })
    .unwrap();
    // Injection does not run application boot hooks.
    app.inject().get("/").send().await.unwrap();
    assert!(log.lock().unwrap().is_empty());
    let (address, shutdown, server) = start(app).await;
    assert!(
        exchange(
            address,
            "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .await
        .ends_with("ok")
    );
    stop(shutdown, server).await;
    assert_eq!(
        *log.lock().unwrap(),
        [
            "root-ready",
            "child-ready",
            "root-listen",
            "child-listen",
            "child-close",
            "root-close"
        ]
    );
}

#[tokio::test]
async fn startup_failure_closes_listener_and_attempts_all_cleanup_hooks() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let closed = Arc::new(AtomicUsize::new(0));
    let mut app = Rustify::new();
    app.add_application_hook(ApplicationHook::OnReady, async |_| {
        Err(Error::internal("startup failed"))
    });
    app.add_application_hook(ApplicationHook::OnClose, async |_| {
        Err(Error::internal("cleanup failed"))
    });
    let closed_hook = closed.clone();
    app.add_application_hook(ApplicationHook::OnClose, move |_| {
        let closed = closed_hook.clone();
        async move {
            closed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let error = app
        .serve(listener, std::future::pending())
        .await
        .unwrap_err();
    assert_eq!(error.diagnostic().message, "startup failed");
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn close_hook_timeout_does_not_hang_shutdown() {
    let mut app = Rustify::with_config(Config {
        shutdown_timeout: Duration::from_millis(20),
        ..Config::default()
    })
    .unwrap();
    app.add_application_hook(ApplicationHook::OnClose, async |_| {
        std::future::pending().await
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), app.serve(listener, async {}))
        .await
        .unwrap();
    assert_eq!(result.unwrap_err().diagnostic().code, "RUSTIFY_HOOK_001");
}

#[tokio::test]
async fn on_request_rejection_closes_unread_bodies_and_only_protects_its_scope() {
    let mut app = Rustify::new();
    app.get("/public", async |_, reply| reply.text("public"))
        .unwrap();
    app.register_with(PluginOptions::new("protected"), |plugin| {
        plugin.add_hook(Hook::OnRequest, async |_| {
            Err(Error::new(
                StatusCode::UNAUTHORIZED,
                "AUTH",
                "Denied",
                "Supply credentials",
            ))
        });
        plugin.post("/protected", async |_, _| panic!("handler must not run"))?;
        Ok(())
    })
    .unwrap();
    let (address, shutdown, server) = start(app).await;
    let response = exchange(
        address,
        "POST /protected HTTP/1.1\r\nHost: localhost\r\nContent-Length: 999\r\n\r\n",
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 401"));
    assert!(response.to_ascii_lowercase().contains("connection: close"));
    assert!(
        exchange(
            address,
            "GET /public HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .await
        .ends_with("public")
    );
    stop(shutdown, server).await;
}

#[tokio::test]
async fn schema_validation_matches_injection_over_real_http() {
    let mut app = Rustify::new();
    app.route(
        Route::new(Method::POST, "/", async |request: Request, reply: Reply| {
            reply.json(request.validated_body().unwrap())
        })
        .body_schema(
            json!({"type":"object", "required":["name"], "properties":{"name":{"type":"string"}}}),
        )
        .response_schema(json!({"type":"object", "required":["name"]})),
    )
    .unwrap();
    let payloads = ["{\"name\":\"Lem\"}", "{\"name\":7}"];
    let mut expected = Vec::new();
    for payload in payloads {
        let response = app
            .inject()
            .post("/")
            .header("content-type", "application/json")
            .body(payload)
            .send()
            .await
            .unwrap();
        expected.push((
            response.status().as_u16(),
            response.json::<serde_json::Value>().unwrap(),
        ));
    }
    let (address, shutdown, server) = start(app).await;
    for (payload, (status, body)) in payloads.into_iter().zip(expected) {
        let response = exchange(address, &format!("POST / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", payload.len(), payload)).await;
        assert!(response.starts_with(&format!("HTTP/1.1 {status}")));
        let actual: serde_json::Value =
            serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(actual, body);
    }
    stop(shutdown, server).await;
}
