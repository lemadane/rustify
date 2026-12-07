use rustify_core::*;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct User {
    name: String,
}

async fn echo(request: Request, reply: Reply) -> Result<Response> {
    reply.json(request.json::<User>()?)
}
fn constrained() -> serde_json::Value {
    json!({"type":"object", "required":["name"], "additionalProperties":false, "properties":{"name":{"type":"string", "minLength":2}}})
}

#[tokio::test]
async fn request_validation_runs_between_hooks_and_never_calls_invalid_handlers() {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let log = Arc::new(Mutex::new(Vec::new()));
    let before = log.clone();
    let after = log.clone();
    let mut app = Rustify::new();
    app.add_hook(Hook::PreValidation, move |request| {
        let log = before.clone();
        async move {
            assert!(request.validated_body().is_none());
            log.lock().unwrap().push("before");
            Ok(request.into())
        }
    });
    app.add_hook(Hook::PreHandler, move |request| {
        let log = after.clone();
        async move {
            assert_eq!(request.validated_body().unwrap()["name"], "Lem");
            log.lock().unwrap().push("after");
            Ok(request.into())
        }
    });
    app.route(
        Route::new(Method::POST, "/", move |request: Request, reply: Reply| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                reply.json(request.validated_body().unwrap())
            }
        })
        .body_schema(constrained())
        .response::<User>(),
    )
    .unwrap();
    let valid = app
        .inject()
        .post("/")
        .json(json!({"name":"Lem"}))
        .send()
        .await
        .unwrap();
    assert_eq!(valid.status(), 200);
    assert_eq!(valid.json::<User>().unwrap().name, "Lem");
    for payload in [
        json!({}),
        json!({"name":"x"}),
        json!({"name":4}),
        json!({"name":"Lem", "password":"secret"}),
    ] {
        let response = app.inject().post("/").json(payload).send().await.unwrap();
        assert_eq!(response.status(), 400);
        assert_eq!(
            response.json::<serde_json::Value>().unwrap()["code"],
            "RUSTIFY_VALIDATION_001"
        );
        assert!(!response.text().unwrap().contains("secret"));
    }
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        *log.lock().unwrap(),
        ["before", "after", "before", "before", "before", "before"]
    );
}

#[tokio::test]
async fn generated_schemas_media_types_and_malformed_json() {
    let mut app = Rustify::new();
    app.route(
        Route::new(Method::POST, "/", echo)
            .body::<User>()
            .response::<User>(),
    )
    .unwrap();
    for (media, body, expected) in [
        ("text/plain", "{}", 415),
        ("application/json", "{", 400),
        ("application/json", "", 400),
        (
            "application/problem+json; charset=utf-8",
            "{\"name\":\"Lem\"}",
            200,
        ),
    ] {
        assert_eq!(
            app.inject()
                .post("/")
                .header("content-type", media)
                .body(body)
                .send()
                .await
                .unwrap()
                .status(),
            expected
        );
    }
}

#[tokio::test]
async fn path_query_and_headers_are_validated_without_coercion() {
    let mut app = Rustify::new();
    app.route(Route::new(Method::GET, "/users/{id}", async |_: Request, reply: Reply| reply.text("ok"))
        .params_schema(json!({"type":"object", "required":["id"], "properties":{"id":{"type":"string", "pattern":"^[0-9]+$"}}}))
        .query_schema(json!({"type":"object", "required":["tag"], "properties":{"tag":{"type":"array", "minItems":2, "items":{"type":"string"}}}}))
        .headers_schema(json!({"type":"object", "required":["x-mode"], "properties":{"x-mode":{"const":"active"}}}))).unwrap();
    assert_eq!(
        app.inject()
            .get("/users/12?tag=a&tag=b")
            .header("X-Mode", "active")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    for uri in ["/users/no?tag=a&tag=b", "/users/12?tag=one", "/users/12"] {
        assert_eq!(
            app.inject()
                .get(uri)
                .header("x-mode", "active")
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    assert_eq!(
        app.inject()
            .get("/users/12?tag=a&tag=b")
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    app.route(
        Route::new(Method::GET, "/number", async |_: Request, reply: Reply| {
            reply.text("ok")
        })
        .query_schema(json!({"type":"object", "properties":{"count":{"type":"integer"}}})),
    )
    .unwrap();
    assert_eq!(
        app.inject()
            .get("/number?count=2")
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
}

#[test]
fn invalid_schemas_and_external_references_fail_transactionally() {
    let mut app = Rustify::new();
    for schema in [
        json!({"type":"invalid"}),
        json!({"minLength":-1}),
        json!({"$ref":"https://example.invalid/schema"}),
        json!({"$ref":"file:///etc/passwd"}),
        json!({"$ref":"#/$defs/missing"}),
    ] {
        let error = app
            .route(Route::new(Method::POST, "/", echo).body_schema(schema))
            .err()
            .unwrap();
        assert_eq!(error.diagnostic().code, "RUSTIFY_SCHEMA_001");
        assert!(app.manifest().routes.is_empty());
    }
    assert!(
        app.register_with(PluginOptions::new("broken"), |plugin| {
            plugin.get("/before", async |_, reply| reply.text("ok"))?;
            plugin
                .route(Route::new(Method::POST, "/bad", echo).body_schema(json!({"type":"bad"})))?;
            Ok(())
        })
        .is_err()
    );
    assert_eq!(app.manifest().scopes.len(), 1);
    assert!(app.manifest().routes.is_empty());
    app.route(Route::new(Method::POST, "/", echo).body::<User>())
        .unwrap();
}

#[tokio::test]
async fn local_references_boolean_schemas_and_formats_work() {
    let mut app = Rustify::new();
    app.route(Route::new(Method::POST, "/email", async |_: Request, reply: Reply| reply.text("ok"))
        .body_schema(json!({"$schema":"https://json-schema.org/draft/2020-12/schema", "$defs":{"email":{"type":"string","format":"email"}}, "$ref":"#/$defs/email"}))).unwrap();
    app.route(Route::new(Method::POST, "/never", echo).body_schema(json!(false)))
        .unwrap();
    assert_eq!(
        app.inject()
            .post("/email")
            .json("dev@example.com")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        app.inject()
            .post("/email")
            .json("invalid")
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        app.inject()
            .post("/never")
            .json(json!({"name":"Lem"}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
}

#[tokio::test]
async fn response_contracts_apply_before_serialization_and_after_send_hooks() {
    let mut app = Rustify::new();
    app.route(
        Route::new(Method::GET, "/wrong", async |_: Request, reply: Reply| {
            reply.json(json!({"password":"secret"}))
        })
        .response::<User>(),
    )
    .unwrap();
    app.route(
        Route::new(Method::GET, "/raw", async |_: Request, _: Reply| {
            let mut response = Response::new("{\"password\":\"secret\"}".into());
            response
                .headers_mut()
                .insert("content-type", "application/json".parse().unwrap());
            Ok(response)
        })
        .response::<User>(),
    )
    .unwrap();
    app.register_with(PluginOptions::new("mutating"), |plugin| {
        plugin.on_send(async |_, mut response| {
            *response.body_mut() = "{\"password\":\"secret\"}".into();
            Ok(response)
        });
        plugin.route(
            Route::new(Method::GET, "/mutated", async |_: Request, reply: Reply| {
                reply.json(json!({"name":"valid"}))
            })
            .response::<User>(),
        )?;
        Ok(())
    })
    .unwrap();
    for path in ["/wrong", "/raw", "/mutated"] {
        let response = app.inject().get(path).send().await.unwrap();
        assert_eq!(response.status(), 500);
        assert!(!response.text().unwrap().contains("secret"));
    }
}

#[tokio::test]
async fn status_specific_contracts_override_success_default_and_check_declared_errors() {
    let mut app = Rustify::new();
    app.route(
        Route::new(Method::GET, "/created", async |_: Request, reply: Reply| {
            reply.status(StatusCode::CREATED).json(json!({"id":1}))
        })
        .response::<User>()
        .response_schema_for(
            StatusCode::CREATED,
            json!({"type":"object", "required":["id"], "properties":{"id":{"type":"integer"}}}),
        ),
    )
    .unwrap();
    app.route(
        Route::new(Method::GET, "/denied", async |_: Request, reply: Reply| {
            reply
                .status(StatusCode::FORBIDDEN)
                .json(json!({"denied":true}))
        })
        .response::<User>()
        .response_schema_for(
            StatusCode::FORBIDDEN,
            json!({"type":"object", "required":["reason"]}),
        ),
    )
    .unwrap();
    app.route(
        Route::new(Method::GET, "/empty", async |_: Request, reply: Reply| {
            reply.status(StatusCode::NO_CONTENT).text("discard")
        })
        .response::<User>(),
    )
    .unwrap();
    assert_eq!(
        app.inject().get("/created").send().await.unwrap().status(),
        201
    );
    assert_eq!(
        app.inject().get("/denied").send().await.unwrap().status(),
        500
    );
    assert!(
        app.inject()
            .get("/empty")
            .send()
            .await
            .unwrap()
            .body()
            .is_empty()
    );
    assert!(
        app.route(
            Route::new(Method::GET, "/bad-status", echo)
                .response_for::<User>(StatusCode::NO_CONTENT)
        )
        .is_err()
    );
}

#[tokio::test]
async fn scoped_error_handling_and_terminal_fallback_cannot_leak_invalid_responses() {
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("users"), |plugin| {
        plugin.set_error_handler(|_| {
            Reply::new()
                .status(StatusCode::BAD_REQUEST)
                .json(json!({"error":"invalid"}))
                .unwrap()
        });
        plugin.route(
            Route::new(Method::POST, "/users", echo)
                .body::<User>()
                .response::<User>()
                .response_schema_for(
                    StatusCode::BAD_REQUEST,
                    json!({"type":"object", "required":["error"]}),
                ),
        )?;
        Ok(())
    })
    .unwrap();
    let response = app
        .inject()
        .post("/users")
        .json(json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    assert_eq!(
        response.json::<serde_json::Value>().unwrap(),
        json!({"error":"invalid"})
    );
    app.set_error_handler(|_| {
        Reply::new()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .text("secret")
            .unwrap()
    });
    app.route(
        Route::new(Method::GET, "/broken", async |_: Request, _: Reply| {
            Err(Error::internal("secret"))
        })
        .response_schema_for(StatusCode::INTERNAL_SERVER_ERROR, json!(false)),
    )
    .unwrap();
    let response = app.inject().get("/broken").send().await.unwrap();
    assert_eq!(response.status(), 500);
    assert!(!response.text().unwrap().contains("secret"));
}

#[tokio::test]
async fn head_suppression_happens_after_contract_checks_and_undeclared_routes_still_work() {
    let mut app = Rustify::new();
    app.route(
        Route::new(Method::GET, "/valid", async |_: Request, reply: Reply| {
            reply.json(User { name: "Lem".into() })
        })
        .response::<User>(),
    )
    .unwrap();
    app.route(
        Route::new(Method::GET, "/invalid", async |_: Request, reply: Reply| {
            reply.text("invalid")
        })
        .response::<User>(),
    )
    .unwrap();
    app.get("/plain", async |_, reply| reply.html("<p>hello</p>"))
        .unwrap();
    let head = app.inject().head("/valid").send().await.unwrap();
    assert_eq!(head.status(), 200);
    assert!(head.body().is_empty());
    assert_eq!(head.headers()["content-length"], "14");
    assert_eq!(
        app.inject().head("/invalid").send().await.unwrap().status(),
        500
    );
    assert_eq!(
        app.inject()
            .get("/plain")
            .send()
            .await
            .unwrap()
            .text()
            .unwrap(),
        "<p>hello</p>"
    );
}

#[tokio::test]
async fn hook_short_circuits_and_scope_specific_contracts_remain_independent() {
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("protected"), |plugin| {
        plugin.add_hook(Hook::PreValidation, async |_| {
            Ok(HookOutcome::Respond(
                Reply::new()
                    .status(StatusCode::UNAUTHORIZED)
                    .text("denied")?,
            ))
        });
        plugin.route(Route::new(Method::POST, "/private", echo).body_schema(json!(false)))?;
        Ok(())
    })
    .unwrap();
    app.route(Route::new(Method::POST, "/public", echo).body::<User>())
        .unwrap();
    assert_eq!(
        app.inject()
            .post("/private")
            .json(json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        app.inject()
            .post("/public")
            .json(json!({"name":"Lem"}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}

#[test]
fn response_decoding_helpers_report_invalid_input() {
    let binary = Response::new(Bytes::from_static(&[255]));
    assert!(binary.text().is_err());
    assert!(binary.json::<serde_json::Value>().is_err());
    let json = Reply::new().json(json!({"name":"Lem"})).unwrap();
    assert_eq!(json.json::<User>().unwrap().name, "Lem");
}
