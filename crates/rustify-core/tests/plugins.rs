use rustify_core::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone)]
struct Label(&'static str);
#[derive(Clone)]
struct Private;

async fn label(request: Request, reply: Reply) -> Result<Response> {
    reply.json(json!({"label": request.state::<Label>().map(|label| label.0), "private": request.state::<Private>().is_some()}))
}

#[tokio::test]
async fn nested_scopes_inherit_late_parent_state_but_do_not_leak() {
    let mut app = Rustify::new();
    app.get("/", label).unwrap();
    app.register_with(PluginOptions::new("private").prefix("/api/"), |plugin| {
        plugin.get("/", label)?;
        plugin.register_with(PluginOptions::new("nested").prefix("/v1"), |child| {
            child.get("/label", label)?;
            Ok(())
        })?;
        plugin.decorate(Label("child")).decorate(Private);
        Ok(())
    })
    .unwrap();
    app.register_with(PluginOptions::new("public"), |plugin| {
        plugin.get("/public", label)?;
        Ok(())
    })
    .unwrap();
    app.decorate(Label("parent"));
    for (path, expected, private) in [
        ("/", "parent", false),
        ("/public", "parent", false),
        ("/api/", "child", true),
        ("/api/v1/label", "child", true),
    ] {
        let response = app.inject().get(path).send().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(response.body()).unwrap();
        assert_eq!(body, json!({"label": expected, "private": private}));
    }
    assert!(app.state::<Private>().is_none());
    assert_eq!(app.manifest().routes[2].scope, 2);
    assert_eq!(app.manifest().scopes[2].parent, Some(1));
}

#[tokio::test]
async fn registration_errors_and_panics_roll_back_nested_routes_hooks_and_services() {
    let mut app = Rustify::new();
    app.get("/existing", label).unwrap();
    let before = serde_json::to_value(app.manifest()).unwrap();
    let failed = app.register_with(PluginOptions::new("bad"), |plugin| {
        plugin.decorate(Private);
        plugin.add_hook(Hook::OnRequest, async |_| {
            Err(Error::bad_request("must never run"))
        });
        plugin.register_with(PluginOptions::new("nested"), |child| {
            child.get("/new", label)?;
            Ok(())
        })?;
        plugin.get("/existing", label)?;
        Ok(())
    });
    assert!(failed.is_err());
    assert_eq!(serde_json::to_value(app.manifest()).unwrap(), before);
    assert!(
        app.register_with(PluginOptions::new("panic"), |plugin| {
            plugin.get("/panic", label)?;
            panic!("registration panic");
        })
        .is_err()
    );
    assert_eq!(serde_json::to_value(app.manifest()).unwrap(), before);
    app.register_with(PluginOptions::new("bad"), |plugin| {
        plugin.get("/new", label)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(app.inject().get("/new").send().await.unwrap().status(), 200);
    assert_eq!(
        app.inject().get("/existing").send().await.unwrap().status(),
        200
    );
}

#[test]
fn dependencies_and_required_services_are_explicit_and_scoped() {
    let mut app = Rustify::new();
    assert!(
        app.register_with(PluginOptions::new("users").depends_on("database"), |_| Ok(
            ()
        ))
        .is_err()
    );
    app.register_with(PluginOptions::new("database"), |plugin| {
        plugin.decorate(Private);
        Ok(())
    })
    .unwrap();
    app.register_with(
        PluginOptions::new("users").depends_on("database"),
        |plugin| {
            // Registration dependencies do not grant sibling service access.
            assert!(plugin.state::<Private>().is_none());
            plugin.require::<Label>();
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        app.validate().unwrap_err().diagnostic().code,
        "RUSTIFY_STATE_001"
    );
    app.decorate(Label("root"));
    app.validate().unwrap();
    assert!(
        app.register_with(PluginOptions::new("database"), |_| Ok(()))
            .is_err()
    );
    assert!(
        app.register_with(PluginOptions::new("bad-prefix").prefix("relative"), |_| Ok(
            ()
        ))
        .is_err()
    );
    assert_eq!(app.manifest().scopes.len(), 3);
}

type Log = Arc<Mutex<Vec<&'static str>>>;
fn record(log: &Log, value: &'static str) {
    log.lock().unwrap().push(value);
}
fn request_hook(
    log: Log,
    marker: &'static str,
) -> impl Fn(Request) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<HookOutcome>> + Send>>
+ Send
+ Sync {
    move |request| {
        let log = log.clone();
        Box::pin(async move {
            record(&log, marker);
            Ok(request.into())
        })
    }
}

#[tokio::test]
async fn hooks_follow_stage_and_ancestry_order_and_can_add_request_local_data() {
    let log: Log = Arc::default();
    let mut app = Rustify::new();
    let plugin_log = log.clone();
    app.register_with(PluginOptions::new("child"), |plugin| {
        plugin.add_hook(
            Hook::OnRequest,
            request_hook(plugin_log.clone(), "child-request"),
        );
        plugin.add_hook(Hook::PreParsing, async |request| {
            assert!(request.body().is_empty());
            Ok(request.into())
        });
        plugin.add_hook(
            Hook::PreValidation,
            request_hook(plugin_log.clone(), "validation"),
        );
        plugin.add_hook(Hook::PreHandler, async |mut request| {
            assert_eq!(request.body(), "body");
            request.extensions_mut().insert(42u32);
            Ok(request.into())
        });
        let log = plugin_log.clone();
        plugin.post("/", move |request, reply| {
            let log = log.clone();
            async move {
                assert_eq!(request.extensions().get::<u32>(), Some(&42));
                record(&log, "handler");
                reply.text("ok")
            }
        })?;
        let log = plugin_log.clone();
        plugin.on_send(move |_, mut response| {
            let log = log.clone();
            async move {
                record(&log, "child-send");
                *response.body_mut() = "changed".into();
                Ok(response)
            }
        });
        Ok(())
    })
    .unwrap();
    // Added after child registration; inheritance is resolved from the completed graph.
    app.add_hook(Hook::OnRequest, request_hook(log.clone(), "root-request"));
    app.add_hook(Hook::PreParsing, request_hook(log.clone(), "parsing"));
    let send_log = log.clone();
    app.on_send(move |_, response| {
        let log = send_log.clone();
        async move {
            record(&log, "root-send");
            Ok(response)
        }
    });
    let response = app.inject().post("/").body("body").send().await.unwrap();
    assert_eq!(response.body(), "changed");
    assert_eq!(response.headers()["content-length"], "7");
    assert_eq!(
        *log.lock().unwrap(),
        [
            "root-request",
            "child-request",
            "parsing",
            "validation",
            "handler",
            "root-send",
            "child-send"
        ]
    );
}

#[tokio::test]
async fn authentication_short_circuits_without_affecting_siblings() {
    let mut app = Rustify::new();
    app.get("/public", async |_, reply| reply.text("public"))
        .unwrap();
    app.register_with(PluginOptions::new("protected"), |plugin| {
        plugin.add_hook(Hook::OnRequest, async |request| {
            if request.headers().get("authorization").is_none() {
                return Ok(HookOutcome::Respond(
                    Reply::new()
                        .status(StatusCode::UNAUTHORIZED)
                        .text("denied")?,
                ));
            }
            Ok(request.into())
        });
        plugin.get("/private", async |_, reply| reply.text("private"))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        app.inject().get("/public").send().await.unwrap().status(),
        200
    );
    let rejected = app.inject().get("/private").send().await.unwrap();
    assert_eq!(rejected.status(), 401);
    assert_eq!(rejected.headers()["connection"], "close");
    assert_eq!(
        app.inject()
            .get("/private")
            .header("authorization", "present")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}

#[tokio::test]
async fn errors_use_the_nearest_handler_and_observers_do_not_recurse() {
    let log: Log = Arc::default();
    let mut app = Rustify::new();
    app.set_error_handler(|error| {
        Reply::new()
            .status(error.status())
            .text("root error")
            .unwrap()
    });
    app.get("/root", async |_, _| Err(Error::bad_request("error")))
        .unwrap();
    app.register_with(PluginOptions::new("child"), |plugin| {
        plugin.set_error_handler(|error| {
            Reply::new()
                .status(error.status())
                .text("child error")
                .unwrap()
        });
        let log = log.clone();
        plugin.add_error_hook(ErrorHook::OnError, move |context, _| {
            let log = log.clone();
            async move {
                assert_eq!(context.route.as_deref(), Some("/child"));
                record(&log, "error");
            }
        });
        plugin.on_send(async |_, _| Err(Error::internal("send failed")));
        plugin.get("/child", async |_, reply| reply.text("success"))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        app.inject().get("/root").send().await.unwrap().body(),
        "root error"
    );
    let response = app.inject().get("/child").send().await.unwrap();
    assert_eq!(response.status(), 500);
    assert_eq!(response.body(), "child error");
    assert_eq!(*log.lock().unwrap(), ["error"]);
}

#[tokio::test]
async fn timeouts_and_panics_in_hooks_are_contained() {
    let log: Log = Arc::default();
    let mut app = Rustify::with_config(Config {
        request_timeout: Duration::from_millis(20),
        ..Config::default()
    })
    .unwrap();
    let timeout_log = log.clone();
    app.add_error_hook(ErrorHook::OnTimeout, move |_, _| {
        let log = timeout_log.clone();
        async move {
            record(&log, "timeout");
        }
    });
    app.add_error_hook(ErrorHook::OnError, async |_, _| panic!("observer failed"));
    app.register_with(PluginOptions::new("slow"), |plugin| {
        plugin.add_hook(Hook::PreHandler, async |_| std::future::pending().await);
        plugin.get("/slow", label)?;
        Ok(())
    })
    .unwrap();
    app.register_with(PluginOptions::new("panic"), |plugin| {
        plugin.add_hook(Hook::OnRequest, async |_| panic!("hook failed"));
        plugin.get("/panic", label)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        app.inject().get("/slow").send().await.unwrap().status(),
        408
    );
    assert_eq!(
        app.inject().get("/panic").send().await.unwrap().status(),
        500
    );
    assert_eq!(*log.lock().unwrap(), ["timeout"]);
}
