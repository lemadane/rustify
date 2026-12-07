use rustify_core::*;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn all_methods_parameters_headers_and_query() {
    let mut app = Rustify::new();
    for method in [
        Method::GET,
        Method::POST,
        Method::PUT,
        Method::PATCH,
        Method::DELETE,
        Method::HEAD,
        Method::OPTIONS,
    ] {
        app.route(Route::new(
            method.clone(),
            "/items/{id}",
            async |request: Request, reply: Reply| {
                assert_eq!(request.param("id")?, "hello world");
                assert_eq!(request.query("q").as_deref(), Some("a b"));
                assert_eq!(request.query_pairs().len(), 2);
                assert_eq!(request.headers()["x-test"], "yes");
                reply
                    .header("x-method", request.method().as_str())?
                    .text("done")
            },
        ))
        .unwrap();
        let response = app
            .inject()
            .method(method.clone())
            .uri("/items/hello%20world?q=a+b&q=two")
            .header("x-test", "yes")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["x-method"], method.as_str());
        assert_eq!(
            response.body().as_ref(),
            if method == Method::HEAD {
                &b""[..]
            } else {
                &b"done"[..]
            }
        );
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct Input {
    name: String,
}
async fn echo(request: Request, reply: Reply) -> Result<Response> {
    reply
        .status(StatusCode::CREATED)
        .json(request.json::<Input>()?)
}

#[tokio::test]
async fn json_media_types_validation_and_errors() {
    let mut app = Rustify::new();
    app.post("/", echo).unwrap();
    let response = app
        .inject()
        .post("/")
        .json(json!({"name": "Lem"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    assert_eq!(response.headers()["content-type"], "application/json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(response.body()).unwrap()["name"],
        "Lem"
    );
    for (media_type, body, status) in [
        ("application/json", "{", 400),
        ("application/json", "{}", 400),
        ("text/plain", "{}", 415),
        (
            "application/problem+json; charset=utf-8",
            "{\"name\":\"ok\"}",
            201,
        ),
    ] {
        let response = app
            .inject()
            .post("/")
            .header("content-type", media_type)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
}

#[tokio::test]
async fn matching_head_allow_and_failed_registration() {
    let mut app = Rustify::new();
    app.get("/users/{id}", async |_, reply| reply.text("dynamic"))
        .unwrap();
    app.get("/users/me", async |_, reply| reply.text("static"))
        .unwrap();
    let error = app
        .get("/users/{name}", async |_, reply| reply.text("bad"))
        .err()
        .unwrap();
    assert_eq!(error.diagnostic().code, "RUSTIFY_ROUTE_002");
    assert_eq!(app.manifest().routes.len(), 2);
    assert_eq!(
        app.inject().get("/users/me").send().await.unwrap().body(),
        "static"
    );
    assert_eq!(
        app.inject().get("/users/1").send().await.unwrap().body(),
        "dynamic"
    );
    let head = app.inject().head("/users/me").send().await.unwrap();
    assert!(head.body().is_empty());
    assert_eq!(head.headers()["content-length"], "6");
    let wrong_method = app.inject().post("/users/me").send().await.unwrap();
    assert_eq!(wrong_method.status(), 405);
    assert_eq!(wrong_method.headers()["allow"], "GET, HEAD");
    assert_eq!(
        app.inject().get("/missing").send().await.unwrap().status(),
        404
    );
    app.head("/users/me", async |_, reply| {
        reply.header("x-explicit", "yes")?.text("head")
    })
    .unwrap();
    assert_eq!(
        app.inject()
            .head("/users/me")
            .send()
            .await
            .unwrap()
            .headers()["x-explicit"],
        "yes"
    );
}

#[tokio::test]
async fn body_limit_deadline_and_internal_error_redaction() {
    let config = Config {
        body_limit: 4,
        request_timeout: Duration::from_millis(20),
        ..Config::default()
    };
    let mut app = Rustify::with_config(config).unwrap();
    app.post("/", async |request, reply| {
        reply.bytes(request.body().clone())
    })
    .unwrap();
    app.get("/slow", async |_, reply| {
        tokio::time::sleep(Duration::from_secs(1)).await;
        reply.text("late")
    })
    .unwrap();
    app.get("/error", async |_, _| {
        Err(Error::internal("password=secret"))
    })
    .unwrap();
    app.get("/panic", async |_, _| {
        panic!("handler failed");
    })
    .unwrap();
    assert_eq!(
        app.inject()
            .post("/")
            .body("1234")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let large = app.inject().post("/").body("12345").send().await.unwrap();
    assert_eq!(large.status(), 413);
    assert_eq!(large.headers()["connection"], "close");
    assert_eq!(
        app.inject().get("/slow").send().await.unwrap().status(),
        408
    );
    for path in ["/error", "/panic"] {
        let response = app.inject().get(path).send().await.unwrap();
        assert_eq!(response.status(), 500);
        assert!(!String::from_utf8_lossy(response.body()).contains("secret"));
    }
}

#[tokio::test]
async fn typed_state_custom_errors_and_response_framing() {
    let mut app = Rustify::new();
    app.decorate(Arc::new(String::from("shared")));
    app.get("/state", async |request, reply| {
        reply.text(request.state::<Arc<String>>().unwrap().as_str())
    })
    .unwrap();
    app.get("/empty", async |_, reply| {
        reply.status(StatusCode::NO_CONTENT).text("discarded")
    })
    .unwrap();
    app.get("/reset", async |_, reply| {
        reply.status(StatusCode::RESET_CONTENT).text("discarded")
    })
    .unwrap();
    app.get("/html", async |_, reply| {
        reply
            .header("content-length", "999")?
            .header("transfer-encoding", "chunked")?
            .html("<p>Hello</p>")
    })
    .unwrap();
    app.set_error_handler(|error| {
        Reply::new()
            .status(error.status())
            .json(json!({"custom": error.diagnostic().code}))
            .unwrap()
    });
    assert_eq!(
        app.inject().get("/state").send().await.unwrap().body(),
        "shared"
    );
    let empty = app.inject().get("/empty").send().await.unwrap();
    assert!(empty.body().is_empty());
    assert!(empty.headers().get("content-length").is_none());
    let reset = app.inject().get("/reset").send().await.unwrap();
    assert!(reset.body().is_empty());
    assert_eq!(reset.headers()["content-length"], "0");
    let html = app.inject().get("/html").send().await.unwrap();
    assert_eq!(html.headers()["content-type"], "text/html; charset=utf-8");
    assert_eq!(html.headers()["content-length"], "12");
    assert!(html.headers().get("transfer-encoding").is_none());
    let missing = app.inject().get("/missing").send().await.unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(missing.body()).unwrap()["custom"],
        "RUSTIFY_NOT_FOUND_001"
    );
}

#[tokio::test]
async fn malformed_parameters_and_injection_are_rejected() {
    let mut app = Rustify::new();
    app.get("/{value}", async |request, reply| {
        reply.text(request.param("value")?)
    })
    .unwrap();
    for path in ["/%ZZ", "/%FF", "/%2"] {
        assert_eq!(app.inject().get(path).send().await.unwrap().status(), 400);
    }
    assert!(app.inject().get("bad uri").send().await.is_err());
    assert!(
        app.inject()
            .header("x-test", "bad\r\nvalue")
            .send()
            .await
            .is_err()
    );
}

#[test]
fn metadata_schemas_and_configuration() {
    let mut app = Rustify::new();
    app.name("Test app");
    app.route(
        Route::new(Method::POST, "/", echo)
            .name("echo")
            .body::<Input>()
            .response::<Input>(),
    )
    .unwrap();
    let manifest = app.manifest();
    assert_eq!(manifest.application, "Test app");
    assert_eq!(manifest.routes[0].name, "echo");
    assert!(manifest.routes[0].source.file.ends_with("framework.rs"));
    assert_eq!(
        manifest.routes[0].body_schema.as_ref().unwrap()["properties"]["name"]["type"],
        "string"
    );
    assert!(
        Rustify::with_config(Config {
            body_limit: 0,
            ..Config::default()
        })
        .is_err()
    );
    assert!(
        app.get("relative", async |_, reply| reply.text("no"))
            .is_err()
    );
    assert!(app.route(Route::new(Method::CONNECT, "/", echo)).is_err());
}

#[test]
fn excessive_route_parameters_are_rejected_without_mutation() {
    let mut app = Rustify::new();
    let path: String = (0..26).map(|i| format!("/{{p{i}}}")).collect();
    assert!(app.get(&path, async |_, reply| reply.text("ok")).is_err());
    assert!(app.manifest().routes.is_empty());
    let allowed: String = (0..25).map(|i| format!("/{{p{i}}}")).collect();
    app.get(&allowed, async |_, reply| reply.text("ok"))
        .unwrap();
    let literal = format!("/{}", "{{literal}}".repeat(30));
    app.get(&literal, async |_, reply| reply.text("ok"))
        .unwrap();
    assert!(
        app.get("/bad\0path", async |_, reply| reply.text("ok"))
            .is_err()
    );
}
