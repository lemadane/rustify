use rustify_web::{prelude::*, security::*};
use std::{sync::Arc, time::Duration};

#[tokio::main]
async fn main() -> Result<()> {
    // Supply your own token; the verifier in a real application should check an identity store.
    let token = std::env::var("RUSTIFY_DEMO_TOKEN")
        .map_err(|_| Error::internal("Set RUSTIFY_DEMO_TOKEN to run this example"))?;
    if token.len() < 32 {
        return Err(Error::internal(
            "Use a demo token of at least 32 characters",
        ));
    }
    let mut app = Rustify::new();
    app.get("/health", async |_, reply| reply.text("ok"))?;
    app.register_with(PluginOptions::new("security").prefix("/api"), |plugin| {
        cors(
            plugin,
            CorsConfig {
                origins: vec!["http://localhost:5173".into()],
                methods: vec![Method::GET, Method::POST],
                allowed_headers: vec!["authorization".parse().unwrap()],
                preflight_paths: vec!["/visits".into(), "/logout".into()],
                credentials: true,
                ..CorsConfig::default()
            },
        )?;
        rate_limit(
            plugin,
            RateLimit::new(30, Duration::from_secs(60))?,
            Arc::new(MemoryRateLimitStore::new(1024)?),
            peer_ip,
        );
        cookies(plugin, None)?;
        // HTTP loopback demo only. Production defaults require HTTPS (Secure cookies).
        sessions(
            plugin,
            SessionConfig {
                cookie: CookieOptions {
                    secure: false,
                    ..CookieOptions::default()
                },
                ..SessionConfig::default()
            },
            Arc::new(MemorySessionStore::new(1024)?),
        )?;
        bearer_auth(plugin, move |candidate| {
            let valid = candidate == token;
            async move { Ok(valid.then_some("demo-user".to_owned())) }
        });
        authorize::<String, _>(plugin, |user| user == "demo-user");
        plugin.post("/visits", async |request, reply| {
            let session = Session::from_request(&request)?;
            let visits = session
                .get("visits")
                .await
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                + 1;
            session.insert("visits", json!(visits)).await?;
            reply.json(json!({"visits": visits}))
        })?;
        plugin.post("/logout", async |request, reply| {
            Session::from_request(&request)?.destroy().await?;
            reply.status(StatusCode::NO_CONTENT).bytes("")
        })?;
        Ok(())
    })?;
    app.listen("127.0.0.1:3000").await
}
