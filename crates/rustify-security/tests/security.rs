use rustify_core::*;
use rustify_security::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

fn cors_config() -> CorsConfig {
    CorsConfig {
        origins: vec!["https://client.example".into()],
        methods: vec![Method::GET, Method::POST],
        allowed_headers: vec![
            "authorization".parse().unwrap(),
            "content-type".parse().unwrap(),
        ],
        exposed_headers: vec!["x-result".parse().unwrap()],
        credentials: true,
        preflight_paths: vec!["/item".into()],
        ..CorsConfig::default()
    }
}
#[tokio::test]
async fn cors_preflights_auth_and_errors_remain_scoped() {
    let mut app = Rustify::new();
    app.get("/public", async |_, reply| reply.text("public"))
        .unwrap();
    app.register_with(PluginOptions::new("api").prefix("/api"), |plugin| {
        cors(plugin, cors_config())?;
        bearer_auth(plugin, async |token| Ok((token == "valid").then_some(true)));
        plugin.get("/item", async |_, _| Err(Error::bad_request("expected")))?;
        Ok(())
    })
    .unwrap();
    let response = app
        .inject()
        .options("/api/item")
        .header("origin", "https://client.example")
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "Authorization, Content-Type",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    assert!(response.body().is_empty());
    assert_eq!(
        response.headers()["access-control-allow-origin"],
        "https://client.example"
    );
    assert_eq!(
        response.headers()["access-control-allow-credentials"],
        "true"
    );
    assert_eq!(
        response.headers()["access-control-allow-methods"],
        "GET, POST"
    );
    assert!(!response.headers().contains_key("www-authenticate"));
    for (header, value) in [
        ("access-control-request-method", "DELETE"),
        ("access-control-request-headers", "x-not-allowed"),
    ] {
        let mut request = app
            .inject()
            .options("/api/item")
            .header("origin", "https://client.example");
        if header != "access-control-request-method" {
            request = request.header("access-control-request-method", "GET");
        }
        assert_eq!(
            request.header(header, value).send().await.unwrap().status(),
            403
        );
    }
    let unauthorized = app
        .inject()
        .get("/api/item")
        .header("origin", "https://client.example")
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), 401);
    assert!(
        unauthorized
            .headers()
            .contains_key("access-control-allow-origin")
    );
    let error = app
        .inject()
        .get("/api/item")
        .header("origin", "https://client.example")
        .header("authorization", "Bearer valid")
        .send()
        .await
        .unwrap();
    assert_eq!(error.status(), 400);
    assert!(error.headers().contains_key("access-control-allow-origin"));
    let denied = app
        .inject()
        .get("/api/item")
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 403);
    assert!(!denied.headers().contains_key("access-control-allow-origin"));
    assert!(denied.headers().contains_key("vary"));
    let public = app
        .inject()
        .get("/public")
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(public.status(), 200);
    assert!(!public.headers().contains_key("vary"));
    assert_eq!(
        app.inject()
            .options("/api/item")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        app.inject()
            .options("/missing")
            .header("origin", "https://client.example")
            .header("access-control-request-method", "GET")
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
}

#[tokio::test]
async fn cors_validates_configuration_and_preserves_vary_without_origin() {
    for origin in [
        "*",
        "null",
        "https://example.com/path",
        "https://example.com/",
        "https://user@example.com",
        "https://example.com?x=1",
    ] {
        let mut app = Rustify::new();
        assert!(
            app.register(|plugin| cors(
                plugin,
                CorsConfig {
                    origins: vec![origin.into()],
                    ..cors_config()
                }
            ))
            .is_err()
        );
        assert!(app.manifest().routes.is_empty());
    }
    let mut app = Rustify::new();
    app.register(|plugin| {
        cors(plugin, cors_config())?;
        plugin.get("/item", async |_, reply| {
            reply.header("vary", "Accept-Encoding")?.text("ok")
        })?;
        Ok(())
    })
    .unwrap();
    let response = app.inject().get("/item").send().await.unwrap();
    assert_eq!(response.headers().get_all("vary").iter().count(), 2);
    assert!(
        !response
            .headers()
            .contains_key("access-control-allow-origin")
    );
    assert_eq!(
        app.inject()
            .get("/item")
            .header("origin", "https://client.example")
            .header("origin", "https://client.example")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
}

#[tokio::test]
async fn bearer_verification_and_authorization_fail_closed_without_leaking_tokens() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut app = Rustify::new();
    let observed = calls.clone();
    app.register(|plugin| {
        bearer_auth(plugin, move |token| {
            let calls = observed.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                match token.as_str() {
                    "admin" => Ok(Some(true)),
                    "reader" => Ok(Some(false)),
                    "failure" => Err(Error::internal("secret backend failure")),
                    _ => Ok(None),
                }
            }
        });
        authorize::<bool, _>(plugin, |admin| *admin);
        plugin.get("/", async |request, reply| {
            assert!(request.context().extension::<Principal<bool>>().unwrap().0);
            reply.text("ok")
        })?;
        Ok(())
    })
    .unwrap();
    for token in [
        "",
        "Basic secret",
        "Bearer ",
        "Bearer =",
        "Bearer a b",
        "Bearer a=b",
    ] {
        let response = app
            .inject()
            .get("/")
            .header("authorization", token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
        assert_eq!(response.headers()["www-authenticate"], "Bearer");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        app.inject()
            .get("/")
            .header("authorization", "Bearer admin")
            .header("authorization", "Bearer admin")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for (token, status) in [
        ("unknown", 401),
        ("reader", 403),
        ("admin", 200),
        ("failure", 500),
    ] {
        let response = app
            .inject()
            .get("/")
            .header("authorization", &format!("bEaReR {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        assert!(!response.text().unwrap().contains("secret"));
    }
    assert_eq!(app.inject().get("/").send().await.unwrap().status(), 401); // principal is per-request
}

fn set_cookie(response: &Response, name: &str) -> String {
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|header| header.to_str().unwrap())
        .find(|header| header.starts_with(&format!("{name}=")))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}
#[tokio::test]
async fn cookies_sign_verify_reject_ambiguity_and_emit_separate_headers() {
    let mut app = Rustify::new();
    app.register(|plugin| {
        cookies(plugin, Some(Key::from(&[7u8; 64])))?;
        plugin.get("/set", async |request, reply| {
            let jar = Cookies::from_request(&request)?;
            jar.set("plain", "a; b", &CookieOptions::default())?;
            jar.set_signed("signed", "private-value", &CookieOptions::default())?;
            reply.text("ok")
        })?;
        plugin.get("/read", async |request, reply| {
            let jar = Cookies::from_request(&request)?;
            reply.json(json!({"signed": jar.get_signed("signed")?, "plain": jar.get("plain")}))
        })?;
        plugin.get("/remove", async |request, reply| {
            Cookies::from_request(&request)?.remove("signed", &CookieOptions::default())?;
            reply.text("ok")
        })?;
        plugin.get("/error", async |request, _| {
            Cookies::from_request(&request)?.set("error", "saved", &CookieOptions::default())?;
            Err(Error::bad_request("expected"))
        })?;
        Ok(())
    })
    .unwrap();
    let response = app.inject().get("/set").send().await.unwrap();
    assert_eq!(response.headers().get_all("set-cookie").iter().count(), 2);
    for header in response.headers().get_all("set-cookie") {
        let header = header.to_str().unwrap();
        assert!(
            header.contains("Secure")
                && header.contains("HttpOnly")
                && header.contains("SameSite=Lax")
                && header.contains("Path=/")
        );
    }
    let signed = set_cookie(&response, "signed");
    let input = format!("{}; {}", signed, set_cookie(&response, "plain"));
    let response = app
        .inject()
        .get("/read")
        .header("cookie", &input)
        .send()
        .await
        .unwrap();
    let data: serde_json::Value = response.json().unwrap();
    assert_eq!(data["signed"], "private-value");
    assert_eq!(data["plain"], "a; b");
    let response = app
        .inject()
        .get("/read")
        .header("cookie", &(signed + "tampered"))
        .send()
        .await
        .unwrap();
    assert!(response.json::<serde_json::Value>().unwrap()["signed"].is_null());
    for input in ["plain=a; plain=b", "plain=a; %70lain=b", "missing-equals"] {
        assert_eq!(
            app.inject()
                .get("/read")
                .header("cookie", input)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    let deleted = app.inject().get("/remove").send().await.unwrap();
    assert!(
        deleted.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    let error = app.inject().get("/error").send().await.unwrap();
    assert_eq!(error.status(), 400);
    assert_eq!(set_cookie(&error, "error"), "error=saved");
}

#[tokio::test]
async fn cookie_options_and_plugin_order_are_validated() {
    let mut app = Rustify::new();
    assert!(
        app.register(|plugin| sessions(
            plugin,
            SessionConfig::default(),
            Arc::new(MemorySessionStore::new(10)?)
        ))
        .is_err()
    );
    app.register(|plugin| {
        cookies(plugin, None)?;
        assert!(cookies(plugin, None).is_err());
        plugin.get("/", async |request, reply| {
            let jar = Cookies::from_request(&request)?;
            let insecure = CookieOptions {
                secure: false,
                ..CookieOptions::default()
            };
            assert!(jar.set("__Host-id", "value", &insecure).is_err());
            assert!(jar.set("__Secure-id", "value", &insecure).is_err());
            assert!(
                jar.set(
                    "x",
                    "value",
                    &CookieOptions {
                        same_site: SameSite::None,
                        ..insecure
                    }
                )
                .is_err()
            );
            assert!(jar.set("bad;name", "x", &CookieOptions::default()).is_err());
            assert!(
                jar.set(
                    "x",
                    "x",
                    &CookieOptions {
                        path: "/; Secure".into(),
                        ..CookieOptions::default()
                    }
                )
                .is_err()
            );
            assert!(
                jar.set("x", &"x".repeat(5000), &CookieOptions::default())
                    .is_err()
            );
            assert!(jar.set_signed("x", "x", &CookieOptions::default()).is_err());
            reply.text("ok")
        })?;
        Ok(())
    })
    .unwrap();
    assert_eq!(app.inject().get("/").send().await.unwrap().status(), 200);
}

fn session_app(store: Arc<dyn SessionStore>) -> Rustify {
    let mut app = Rustify::new();
    app.register(|plugin| {
        cookies(plugin, None)?;
        sessions(plugin, SessionConfig::default(), store)?;
        plugin.get("/read", async |request, reply| {
            reply.json(Session::from_request(&request)?.get("user").await)
        })?;
        plugin.post("/write", async |request, reply| {
            Session::from_request(&request)?
                .insert("user", json!("alice"))
                .await?;
            reply.text("ok")
        })?;
        plugin.post("/rotate", async |request, reply| {
            Session::from_request(&request)?.regenerate().await?;
            reply.text("ok")
        })?;
        plugin.post("/destroy", async |request, reply| {
            let session = Session::from_request(&request)?;
            session.destroy().await?;
            assert!(session.insert("user", json!("bad")).await.is_err());
            reply.text("ok")
        })?;
        Ok(())
    })
    .unwrap();
    app
}
#[tokio::test]
async fn sessions_are_lazy_persist_rotate_and_invalidate_without_fixation() {
    let app = session_app(Arc::new(MemorySessionStore::new(10).unwrap()));
    let read = app.inject().get("/read").send().await.unwrap();
    assert!(!read.headers().contains_key("set-cookie"));
    assert_eq!(read.headers()["cache-control"], "no-store");
    let hostile = format!("rustify.sid={}", "a".repeat(64));
    let write = app
        .inject()
        .post("/write")
        .header("cookie", &hostile)
        .send()
        .await
        .unwrap();
    assert_eq!(write.status(), 200);
    let first = set_cookie(&write, "rustify.sid");
    assert_ne!(first, hostile);
    assert_eq!(first.len(), "rustify.sid=".len() + 64);
    assert_eq!(
        app.inject()
            .get("/read")
            .header("cookie", &first)
            .send()
            .await
            .unwrap()
            .json::<String>()
            .unwrap(),
        "alice"
    );
    let rotated = app
        .inject()
        .post("/rotate")
        .header("cookie", &first)
        .send()
        .await
        .unwrap();
    let second = set_cookie(&rotated, "rustify.sid");
    assert_ne!(first, second);
    assert!(
        app.inject()
            .get("/read")
            .header("cookie", &first)
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .unwrap()
            .is_null()
    );
    assert_eq!(
        app.inject()
            .get("/read")
            .header("cookie", &second)
            .send()
            .await
            .unwrap()
            .json::<String>()
            .unwrap(),
        "alice"
    );
    let destroyed = app
        .inject()
        .post("/destroy")
        .header("cookie", &second)
        .send()
        .await
        .unwrap();
    assert!(
        destroyed.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert!(
        app.inject()
            .get("/read")
            .header("cookie", &second)
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .unwrap()
            .is_null()
    );
}

#[tokio::test]
async fn session_store_enforces_expiry_capacity_and_no_resurrection() {
    let store = MemorySessionStore::new(1).unwrap();
    let record = SessionRecord {
        data: Default::default(),
        expires_at: SystemTime::now() + Duration::from_secs(30),
    };
    assert!(store.create("a", record.clone()).await.unwrap());
    assert!(!store.create("a", record.clone()).await.unwrap());
    assert_eq!(store.create("b", record).await.unwrap_err().status(), 503);
    assert!(store.delete("a").await.unwrap());
    assert!(!store.delete("a").await.unwrap());
    assert!(!store.update("a", Default::default()).await.unwrap());
    assert!(store.load("a").await.unwrap().is_none());
    assert!(
        !store
            .create(
                "expired",
                SessionRecord {
                    data: Default::default(),
                    expires_at: SystemTime::UNIX_EPOCH
                }
            )
            .await
            .unwrap()
    );
    // An already stored record expires on load and update, not only on creation.
    let record = SessionRecord {
        data: Default::default(),
        expires_at: SystemTime::now() + Duration::from_millis(20),
    };
    assert!(store.create("short", record).await.unwrap());
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(store.load("short").await.unwrap().is_none());
    assert!(!store.update("short", Default::default()).await.unwrap());
}

#[tokio::test]
async fn session_capacity_and_data_limits_fail_closed() {
    let app = session_app(Arc::new(MemorySessionStore::new(1).unwrap()));
    assert_eq!(
        app.inject().post("/write").send().await.unwrap().status(),
        200
    );
    let full = app.inject().post("/write").send().await.unwrap();
    assert_eq!(full.status(), 503);
    assert!(!full.headers().contains_key("set-cookie"));
    let mut app = Rustify::new();
    app.register(|plugin| {
        cookies(plugin, None)?;
        sessions(
            plugin,
            SessionConfig {
                max_data_bytes: 10,
                ..SessionConfig::default()
            },
            Arc::new(MemorySessionStore::new(1)?),
        )?;
        plugin.get("/", async |request, reply| {
            Session::from_request(&request)?
                .insert("user", json!("too long"))
                .await?;
            reply.text("unreachable")
        })?;
        Ok(())
    })
    .unwrap();
    assert_eq!(app.inject().get("/").send().await.unwrap().status(), 500);
}

#[tokio::test]
async fn limiter_counts_atomically_and_never_trusts_forwarded_headers() {
    let mut app = Rustify::new();
    app.register(|plugin| {
        rate_limit(
            plugin,
            RateLimit::new(3, Duration::from_secs(60))?,
            Arc::new(MemoryRateLimitStore::new(10)?),
            peer_ip,
        );
        plugin.get("/", async |_, reply| reply.text("ok"))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(app.inject().get("/").send().await.unwrap().status(), 500);
    let app = Arc::new(app);
    let mut tasks = tokio::task::JoinSet::new();
    for number in 0..20 {
        let app = app.clone();
        tasks.spawn(async move {
            app.inject()
                .get("/")
                .peer_addr("127.0.0.1:1234".parse().unwrap())
                .header("x-forwarded-for", &format!("10.0.0.{number}"))
                .send()
                .await
                .unwrap()
        });
    }
    let mut accepted = 0;
    while let Some(response) = tasks.join_next().await {
        let response = response.unwrap();
        if response.status() == 200 {
            accepted += 1;
        } else {
            assert_eq!(response.status(), 429);
            assert!(
                response.headers()["retry-after"]
                    .to_str()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
                    > 0
            );
        }
    }
    assert_eq!(accepted, 3);
    assert_eq!(
        app.inject()
            .get("/")
            .peer_addr("127.0.0.2:1234".parse().unwrap())
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}

#[tokio::test]
async fn stale_session_handles_cannot_write_or_rotate_after_logout() {
    let store = Arc::new(MemorySessionStore::new(10).unwrap());
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut app = Rustify::new();
    app.register(|plugin| {
        cookies(plugin, None)?;
        sessions(plugin, SessionConfig::default(), store)?;
        plugin.get("/", move |request, reply| {
            let sender = sender.clone();
            async move {
                let session = Session::from_request(&request)?;
                session.insert("user", json!("alice")).await?;
                sender
                    .send(session)
                    .map_err(|_| Error::internal("test receiver closed"))?;
                reply.text("ok")
            }
        })?;
        Ok(())
    })
    .unwrap();
    let created = app.inject().get("/").send().await.unwrap();
    let original = receiver.recv().await.unwrap();
    let cookie = set_cookie(&created, "rustify.sid");
    assert_eq!(
        app.inject()
            .get("/")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let stale = receiver.recv().await.unwrap();
    original.destroy().await.unwrap();
    assert!(stale.insert("user", json!("attacker")).await.is_err());
    assert!(stale.regenerate().await.is_err());
}

struct FailedStore;
impl RateLimitStore for FailedStore {
    fn check<'a>(&'a self, _: &'a str, _: RateLimit) -> StoreFuture<'a, RateLimitDecision> {
        Box::pin(async { Err(Error::internal("backend-secret")) })
    }
}
#[tokio::test]
async fn external_store_failure_does_not_bypass_limit_or_leak_diagnostics() {
    let mut app = Rustify::new();
    app.register(|plugin| {
        rate_limit(
            plugin,
            RateLimit::new(1, Duration::from_secs(1))?,
            Arc::new(FailedStore),
            |_| Ok("global".into()),
        );
        plugin.get("/", async |_, _| panic!("must not execute"))?;
        Ok(())
    })
    .unwrap();
    let response = app.inject().get("/").send().await.unwrap();
    assert_eq!(response.status(), 500);
    assert!(!response.text().unwrap().contains("backend-secret"));
}

#[tokio::test]
async fn real_http_preflight_cookie_and_peer_limit_match_injection() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };
    async fn exchange(address: std::net::SocketAddr, raw: &str) -> String {
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut response = String::new();
        tokio::time::timeout(Duration::from_secs(3), stream.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        response
    }
    let mut app = Rustify::new();
    app.register(|plugin| {
        cors(plugin, cors_config())?;
        cookies(plugin, None)?;
        rate_limit(
            plugin,
            RateLimit::new(2, Duration::from_secs(60))?,
            Arc::new(MemoryRateLimitStore::new(10)?),
            peer_ip,
        );
        plugin.get("/item", async |request, reply| {
            assert!(request.peer_addr().is_some());
            Cookies::from_request(&request)?.set("wire", "yes", &CookieOptions::default())?;
            reply.text("ok")
        })?;
        Ok(())
    })
    .unwrap();
    let expected = app
        .inject()
        .get("/item")
        .peer_addr("192.0.2.1:10".parse().unwrap())
        .header("origin", "https://client.example")
        .send()
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(app.serve(listener, async {
        let _ = stopped.await;
    }));
    let preflight = exchange(address, "OPTIONS /item HTTP/1.1\r\nHost: localhost\r\nOrigin: https://client.example\r\nAccess-Control-Request-Method: GET\r\nConnection: close\r\n\r\n").await;
    assert!(preflight.starts_with("HTTP/1.1 204"));
    assert!(preflight.contains("access-control-allow-origin: https://client.example"));
    let raw = "GET /item HTTP/1.1\r\nHost: localhost\r\nOrigin: https://client.example\r\nConnection: close\r\n\r\n";
    for _ in 0..2 {
        let response = exchange(address, raw).await;
        assert!(response.starts_with("HTTP/1.1 200"));
        assert!(response.ends_with(expected.text().unwrap()));
        assert!(response.contains(expected.headers()["set-cookie"].to_str().unwrap()));
    }
    let response = exchange(address, raw).await;
    assert!(response.starts_with("HTTP/1.1 429"));
    assert!(response.contains("retry-after:"));
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
