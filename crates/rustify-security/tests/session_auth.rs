#![cfg(feature = "session-auth")]
use rustify_core::*;
use rustify_security::{session_auth::*, *};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

const ORIGIN: &str = "https://app.example";
fn profile(id: String, admin: bool) -> AuthUser {
    let mut user = AuthUser::new(id);
    user.username = Some("alice".into());
    user.roles = vec![if admin { "ADMIN" } else { "USER" }.into()];
    user
}
fn install_base(p: &mut Plugin<'_>, store: Arc<dyn SessionStore>) -> Result<()> {
    cookies(p, None)?;
    sessions(
        p,
        SessionConfig {
            cookie_name: "__Host-Session".into(),
            ..SessionConfig::default()
        },
        store,
    )
}
fn app(
    store: Arc<dyn SessionStore>,
    enabled: Arc<AtomicBool>,
    admin: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
) -> Rustify {
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("api").prefix("/api"), |p| {
        cors(
            p,
            CorsConfig {
                origins: vec![ORIGIN.into()],
                methods: vec![Method::GET, Method::POST],
                credentials: true,
                allowed_headers: vec![
                    "content-type".parse().unwrap(),
                    "x-csrf-token".parse().unwrap(),
                ],
                preflight_paths: vec!["/auth/login".into()],
                ..CorsConfig::default()
            },
        )?;
        install_base(p, store)?;
        session_auth(
            p,
            SessionAuthConfig::new(ORIGIN),
            move |credentials| {
                calls.fetch_add(1, Ordering::SeqCst);
                async move {
                    Ok(
                        (credentials.username == "alice"
                            && credentials.password == "test-password")
                            .then(|| "user-1".into()),
                    )
                }
            },
            move |id| {
                let enabled = enabled.load(Ordering::SeqCst);
                let admin = admin.load(Ordering::SeqCst);
                async move { Ok(enabled.then(|| profile(id, admin))) }
            },
        )?;
        p.register_with(PluginOptions::new("auth").prefix("/auth"), auth_routes)?;
        p.register_with(PluginOptions::new("private"), |p| {
            require_auth(p)?;
            p.get("/orders", async |_, reply| reply.json(json!([])))?;
            p.post("/orders", async |_, reply| reply.json(json!({"ok":true})))?;
            p.register_with(PluginOptions::new("admin"), |p| {
                authorize::<AuthUser, _>(p, |user| user.has_role("ADMIN"));
                p.get("/admin", async |_, reply| reply.json(json!({"ok":true})))?;
                Ok(())
            })?;
            Ok(())
        })?;
        Ok(())
    })
    .unwrap();
    app.get("/public", async |request, reply| {
        assert!(
            request
                .context()
                .extension::<Principal<AuthUser>>()
                .is_none()
        );
        reply.text("public")
    })
    .unwrap();
    app
}
fn basic() -> Rustify {
    app(
        Arc::new(MemorySessionStore::new(20).unwrap()),
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    )
}
fn cookie(response: &Response) -> String {
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|h| h.to_str().unwrap())
        .find(|h| h.starts_with("__Host-Session=") && !h.contains("Max-Age=0"))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}
fn id(cookie: &str) -> &str {
    cookie.split_once('=').unwrap().1
}
fn json_body(response: &Response) -> serde_json::Value {
    serde_json::from_slice(response.body()).unwrap()
}
async fn csrf(app: &Rustify, existing: Option<&str>) -> (String, String) {
    let mut req = app.inject().get("/api/auth/csrf");
    if let Some(cookie) = existing {
        req = req.header("cookie", cookie);
    }
    let response = req.send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    (
        existing
            .map(str::to_owned)
            .unwrap_or_else(|| cookie(&response)),
        json_body(&response)["csrfToken"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}
async fn login(app: &Rustify, cookie: &str, token: &str) -> Response {
    app.inject()
        .post("/api/auth/login")
        .header("origin", ORIGIN)
        .header("cookie", cookie)
        .header("x-csrf-token", token)
        .json(json!({"username":"alice","password":"test-password"}))
        .send()
        .await
        .unwrap()
}
#[tokio::test]
async fn primal_contract_rotation_csrf_logout_and_scope() {
    let app = basic();
    let response = app.inject().get("/api/auth/session").send().await.unwrap();
    assert_eq!(response.status(), 401);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(!response.headers().contains_key("set-cookie"));
    let (anonymous, token) = csrf(&app, None).await;
    let response = login(&app, &anonymous, &token).await;
    assert_eq!(response.status(), 200);
    let authenticated = cookie(&response);
    assert_ne!(anonymous, authenticated);
    assert_eq!(
        json_body(&response),
        json!({"authenticated":true,"user":{"id":"user-1","username":"alice","roles":["USER"]}})
    );
    let body = response.text().unwrap();
    for secret in ["test-password", id(&anonymous), id(&authenticated), &token] {
        assert!(!body.contains(secret));
    }
    let header = response.headers()["set-cookie"].to_str().unwrap();
    for flag in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
        assert!(header.contains(flag));
    }
    for (cookie, expected) in [(&anonymous, 401), (&authenticated, 200)] {
        let response = app
            .inject()
            .get("/api/auth/session")
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
    assert_eq!(
        app.inject()
            .get("/api/orders")
            .header("cookie", &authenticated)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        app.inject()
            .get("/api/admin")
            .header("cookie", &authenticated)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        app.inject()
            .post("/api/orders")
            .header("origin", ORIGIN)
            .header("cookie", &authenticated)
            .header("x-csrf-token", &token)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let (_, new_token) = csrf(&app, Some(&authenticated)).await;
    assert_ne!(new_token, token);
    assert_eq!(
        app.inject()
            .post("/api/orders")
            .header("origin", ORIGIN)
            .header("cookie", &authenticated)
            .header("x-csrf-token", &new_token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let logout = app
        .inject()
        .post("/api/auth/logout")
        .header("origin", ORIGIN)
        .header("cookie", &authenticated)
        .header("x-csrf-token", &new_token)
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), 204);
    assert!(logout.body().is_empty());
    assert!(
        logout.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(
        app.inject()
            .get("/api/auth/session")
            .header("cookie", &authenticated)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        app.inject()
            .get("/public")
            .header("cookie", &authenticated)
            .send()
            .await
            .unwrap()
            .body(),
        "public"
    );
}
#[tokio::test]
async fn csrf_origin_and_login_validation_precede_verification() {
    let calls = Arc::new(AtomicUsize::new(0));
    let app = app(
        Arc::new(MemorySessionStore::new(20).unwrap()),
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
        calls.clone(),
    );
    let (cookie, token) = csrf(&app, None).await;
    for (origin, supplied) in [
        ("https://evil.example", token.as_str()),
        (ORIGIN, "bad"),
        ("null", &token),
    ] {
        let response = app
            .inject()
            .post("/api/auth/login")
            .header("origin", origin)
            .header("cookie", &cookie)
            .header("x-csrf-token", supplied)
            .json(json!({"username":"alice","password":"test-password"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
    }
    for header in ["origin", "x-csrf-token"] {
        let value = if header == "origin" { ORIGIN } else { &token };
        assert_eq!(
            app.inject()
                .post("/api/auth/login")
                .header("origin", ORIGIN)
                .header("cookie", &cookie)
                .header("x-csrf-token", &token)
                .header(header, value)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    assert_eq!(
        app.inject()
            .post("/api/auth/logout")
            .header("cookie", &cookie)
            .header("x-csrf-token", &token)
            .header("x-forwarded-host", "app.example")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        app.inject()
            .post("/api/auth/login")
            .header("origin", ORIGIN)
            .header("cookie", &cookie)
            .header("x-csrf-token", &token)
            .header("content-type", "text/plain")
            .body("{}")
            .send()
            .await
            .unwrap()
            .status(),
        415
    );
    for body in [
        json!({}),
        json!({"username":"alice","password":"test-password","roles":["ADMIN"]}),
    ] {
        assert_eq!(
            app.inject()
                .post("/api/auth/login")
                .header("origin", ORIGIN)
                .header("cookie", &cookie)
                .header("x-csrf-token", &token)
                .json(body)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    assert_eq!(
        app.inject()
            .post("/api/auth/login")
            .header("origin", ORIGIN)
            .header("cookie", &cookie)
            .header("x-csrf-token", &token)
            .body("x".repeat(8193))
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let wrong = app
        .inject()
        .post("/api/auth/login")
        .header("origin", ORIGIN)
        .header("cookie", &cookie)
        .header("x-csrf-token", &token)
        .json(json!({"username":"alice","password":"wrong"}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), 401);
    assert!(!wrong.headers().contains_key("set-cookie"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let preflight = app
        .inject()
        .options("/api/auth/login")
        .header("origin", ORIGIN)
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "Content-Type, X-CSRF-Token",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), 204);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn roles_and_disabled_accounts_are_reloaded_and_expiry_is_enforced() {
    let enabled = Arc::new(AtomicBool::new(true));
    let admin = Arc::new(AtomicBool::new(true));
    let store = Arc::new(MemorySessionStore::new(20).unwrap());
    let app = app(
        store.clone(),
        enabled.clone(),
        admin.clone(),
        Arc::new(AtomicUsize::new(0)),
    );
    let (anon, token) = csrf(&app, None).await;
    let cookie = cookie(&login(&app, &anon, &token).await);
    assert_eq!(
        app.inject()
            .get("/api/admin")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    admin.store(false, Ordering::SeqCst);
    assert_eq!(
        app.inject()
            .get("/api/admin")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    enabled.store(false, Ordering::SeqCst);
    assert_eq!(
        app.inject()
            .get("/api/orders")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    enabled.store(true, Ordering::SeqCst);
    let mut record = store.load(id(&cookie)).await.unwrap().unwrap();
    assert!(store.delete(id(&cookie)).await.unwrap());
    record.expires_at = SystemTime::now() + Duration::from_millis(10);
    assert!(store.create(id(&cookie), record).await.unwrap());
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        app.inject()
            .get("/api/auth/session")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
}
struct FaultStore {
    inner: MemorySessionStore,
    fail_create: AtomicBool,
    fail_delete: AtomicBool,
}
impl SessionStore for FaultStore {
    fn load<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<SessionRecord>> {
        self.inner.load(id)
    }
    fn create<'a>(&'a self, id: &'a str, record: SessionRecord) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            if self.fail_create.load(Ordering::SeqCst) {
                Err(Error::internal("private storage detail"))
            } else {
                self.inner.create(id, record).await
            }
        })
    }
    fn update<'a>(
        &'a self,
        id: &'a str,
        data: serde_json::Map<String, serde_json::Value>,
    ) -> StoreFuture<'a, bool> {
        self.inner.update(id, data)
    }
    fn delete<'a>(&'a self, id: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            if self.fail_delete.load(Ordering::SeqCst) {
                Err(Error::internal("private storage detail"))
            } else {
                self.inner.delete(id).await
            }
        })
    }
}
#[tokio::test]
async fn failed_rotation_never_authenticates_old_id_and_logout_fails_closed() {
    let store = Arc::new(FaultStore {
        inner: MemorySessionStore::new(20).unwrap(),
        fail_create: AtomicBool::new(false),
        fail_delete: AtomicBool::new(false),
    });
    let app = app(
        store.clone(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let (anon, token) = csrf(&app, None).await;
    store.fail_create.store(true, Ordering::SeqCst);
    let response = login(&app, &anon, &token).await;
    assert_eq!(response.status(), 503);
    assert!(store.load(id(&anon)).await.unwrap().is_none());
    assert!(!response.text().unwrap().contains("private storage detail"));
    store.fail_create.store(false, Ordering::SeqCst);
    let (anon, token) = csrf(&app, None).await;
    let cookie = cookie(&login(&app, &anon, &token).await);
    let (_, token) = csrf(&app, Some(&cookie)).await;
    store.fail_delete.store(true, Ordering::SeqCst);
    let response = app
        .inject()
        .post("/api/auth/logout")
        .header("origin", ORIGIN)
        .header("cookie", &cookie)
        .header("x-csrf-token", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    assert!(store.load(id(&cookie)).await.unwrap().is_some());
}
#[tokio::test]
async fn bounded_presessions_and_registration_rollback() {
    let app = app(
        Arc::new(MemorySessionStore::new(1).unwrap()),
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let (_, _) = csrf(&app, None).await;
    assert_eq!(
        app.inject()
            .get("/api/auth/csrf")
            .send()
            .await
            .unwrap()
            .status(),
        503
    );
    let mut app = Rustify::new();
    assert!(
        app.register(|p| session_auth(
            p,
            SessionAuthConfig::new(ORIGIN),
            async |_| Ok(None),
            async |_| Ok(None)
        ))
        .is_err()
    );
    let before = app.manifest();
    assert!(
        app.register_with(PluginOptions::new("rollback"), |p| {
            install_base(p, Arc::new(MemorySessionStore::new(2)?))?;
            session_auth(
                p,
                SessionAuthConfig::new(ORIGIN),
                async |_| Ok(None),
                async |_| Ok(None),
            )?;
            p.get("/session", async |_, reply| reply.text("conflict"))?;
            auth_routes(p)
        })
        .is_err()
    );
    assert_eq!(app.manifest().routes.len(), before.routes.len());
    assert!(
        app.inject()
            .get("/csrf")
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
}

#[tokio::test]
async fn login_inflight_cannot_resurrect_a_logged_out_session() {
    let store = Arc::new(MemorySessionStore::new(10).unwrap());
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("api").prefix("/api"), |p| {
        install_base(p, store.clone())?;
        let entered = entered.clone();
        let release = release.clone();
        session_auth(
            p,
            SessionAuthConfig::new(ORIGIN),
            move |_| {
                let entered = entered.clone();
                let release = release.clone();
                async move {
                    entered.notify_one();
                    release.notified().await;
                    Ok(Some("user-1".into()))
                }
            },
            async |id| Ok(Some(profile(id, false))),
        )?;
        p.register_with(PluginOptions::new("auth").prefix("/auth"), auth_routes)?;
        Ok(())
    })
    .unwrap();
    let (cookie, token) = csrf(&app, None).await;
    let app = Arc::new(app);
    let task = {
        let app = app.clone();
        let cookie = cookie.clone();
        let token = token.clone();
        tokio::spawn(async move { login(&app, &cookie, &token).await })
    };
    entered.notified().await;
    assert_eq!(
        app.inject()
            .post("/api/auth/logout")
            .header("origin", ORIGIN)
            .header("cookie", &cookie)
            .header("x-csrf-token", &token)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    release.notify_one();
    assert_eq!(task.await.unwrap().status(), 503);
    assert!(store.load(id(&cookie)).await.unwrap().is_none());
}

#[tokio::test]
async fn verifier_and_lookup_errors_are_redacted_and_never_issue_authenticated_sessions() {
    for fail_verify in [true, false] {
        let mut app = Rustify::new();
        app.register_with(PluginOptions::new("api").prefix("/api"), |p| {
            install_base(p, Arc::new(MemorySessionStore::new(10)?))?;
            session_auth(
                p,
                SessionAuthConfig::new(ORIGIN),
                move |_| async move {
                    if fail_verify {
                        Err(Error::bad_request("private password backend"))
                    } else {
                        Ok(Some("user-1".into()))
                    }
                },
                async |_| Err(Error::bad_request("private lookup backend")),
            )?;
            p.register_with(PluginOptions::new("auth").prefix("/auth"), auth_routes)?;
            Ok(())
        })
        .unwrap();
        let (cookie, token) = csrf(&app, None).await;
        let response = login(&app, &cookie, &token).await;
        assert_eq!(response.status(), 503);
        assert!(!response.text().unwrap().contains("private"));
        assert!(!response.headers().contains_key("set-cookie"));
        assert_eq!(
            app.inject()
                .get("/api/auth/session")
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
    }
}

#[tokio::test]
async fn real_http_primal_login_restore_and_logout() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };
    async fn exchange(
        address: std::net::SocketAddr,
        method: &str,
        path: &str,
        cookie: &str,
        token: &str,
        body: &str,
    ) -> (u16, String, serde_json::Value) {
        let mut socket = TcpStream::connect(address).await.unwrap();
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nOrigin: {ORIGIN}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        if !cookie.is_empty() {
            request.push_str(&format!("Cookie: {cookie}\r\n"));
        }
        if !token.is_empty() {
            request.push_str(&format!("X-CSRF-Token: {token}\r\n"));
        }
        request.push_str(&format!("\r\n{body}"));
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut output = String::new();
        tokio::time::timeout(Duration::from_secs(3), socket.read_to_string(&mut output))
            .await
            .unwrap()
            .unwrap();
        let (head, body) = output.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert!(head.contains("cache-control: no-store"));
        let cookie = head
            .lines()
            .filter_map(|line| line.strip_prefix("set-cookie: "))
            .find(|line| !line.contains("Max-Age=0"))
            .map(|line| line.split(';').next().unwrap().to_owned())
            .unwrap_or_default();
        let body = if body.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_str(body).unwrap()
        };
        (status, cookie, body)
    }
    let app = basic();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(app.serve(listener, async {
        let _ = stopped.await;
    }));
    let (status, anon, value) = exchange(address, "GET", "/api/auth/csrf", "", "", "").await;
    assert_eq!(status, 200);
    let token = value["csrfToken"].as_str().unwrap();
    let (status, cookie, value) = exchange(
        address,
        "POST",
        "/api/auth/login",
        &anon,
        token,
        r#"{"username":"alice","password":"test-password"}"#,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(value["authenticated"], true);
    assert_ne!(cookie, anon);
    assert_eq!(
        exchange(address, "GET", "/api/auth/session", &cookie, "", "")
            .await
            .0,
        200
    );
    assert_eq!(
        exchange(address, "GET", "/api/auth/session", &anon, "", "")
            .await
            .0,
        401
    );
    let (_, _, value) = exchange(address, "GET", "/api/auth/csrf", &cookie, "", "").await;
    let token = value["csrfToken"].as_str().unwrap();
    assert_eq!(
        exchange(address, "POST", "/api/auth/logout", &cookie, token, "")
            .await
            .0,
        204
    );
    assert_eq!(
        exchange(address, "GET", "/api/auth/session", &cookie, "", "")
            .await
            .0,
        401
    );
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn installation_policy_and_custom_handler_methods_fail_closed() {
    for origin in [
        "*",
        "null",
        "https://app.example/",
        "https://user:password@app.example",
        "https://app.example/path",
    ] {
        let mut app = Rustify::new();
        assert!(
            app.register(|p| {
                install_base(p, Arc::new(MemorySessionStore::new(2)?))?;
                session_auth(
                    p,
                    SessionAuthConfig::new(origin),
                    async |_| Ok(None),
                    async |_| Ok(None),
                )
            })
            .is_err()
        );
        assert!(app.manifest().scopes.len() <= 1);
    }
    let mut app = Rustify::new();
    app.register(|p| {
        install_base(p, Arc::new(MemorySessionStore::new(2)?))?;
        session_auth(
            p,
            SessionAuthConfig::new(ORIGIN),
            async |_| panic!("must not verify"),
            async |_| Ok(None),
        )?;
        assert!(
            session_auth(
                p,
                SessionAuthConfig::new(ORIGIN),
                async |_| Ok(None),
                async |_| Ok(None)
            )
            .is_err()
        );
        p.get("/wrong-login-method", rustify_security::session_auth::login)?;
        p.get("/wrong-logout-method", logout)?;
        Ok(())
    })
    .unwrap();
    for path in ["/wrong-login-method", "/wrong-logout-method"] {
        assert_eq!(app.inject().get(path).send().await.unwrap().status(), 405);
    }
}
