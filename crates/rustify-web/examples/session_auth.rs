//! Single-account loopback example. Supply an Argon2id PHC hash through the environment.
use argon2::{Argon2, PasswordVerifier};
use rustify_web::{
    prelude::*,
    security::{
        CookieOptions, MemoryRateLimitStore, MemorySessionStore, RateLimit, SessionConfig,
        authorize, cookies, peer_ip, rate_limit, sessions,
    },
    session_auth::{AuthUser, SessionAuthConfig, auth_routes, require_auth, session_auth},
};
use std::{sync::Arc, time::Duration};

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let username = std::env::var("RUSTIFY_AUTH_USERNAME")?;
    let password_hash = std::env::var("RUSTIFY_AUTH_PASSWORD_HASH")?;
    if username.is_empty()
        || !password_hash.starts_with("$argon2id$")
        || argon2::password_hash::phc::PasswordHash::new(&password_hash).is_err()
    {
        return Err("Supply a username and an Argon2id PHC password hash".into());
    }
    let user_name = username.clone();
    let permits = Arc::new(tokio::sync::Semaphore::new(2));
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("api").prefix("/api"), |api| {
        rate_limit(
            api,
            RateLimit::new(60, Duration::from_secs(60))?,
            Arc::new(MemoryRateLimitStore::new(1024)?),
            peer_ip,
        );
        cookies(api, None)?;
        sessions(
            api,
            SessionConfig {
                cookie_name: "rustify.auth.demo".into(),
                cookie: CookieOptions {
                    secure: false,
                    ..CookieOptions::default()
                },
                ..SessionConfig::default()
            },
            Arc::new(MemorySessionStore::new(1024)?),
        )?;
        session_auth(
            api,
            SessionAuthConfig::new("http://127.0.0.1:3000"),
            move |credentials| {
                let username = username.clone();
                let password_hash = password_hash.clone();
                let permits = permits.clone();
                async move {
                    let permit = permits
                        .try_acquire_owned()
                        .map_err(|_| Error::internal("Verifier busy"))?;
                    tokio::task::spawn_blocking(move || {
                        // Keep the permit in the worker even if the request is cancelled.
                        let _permit = permit;
                        let valid = Argon2::default()
                            .verify_password(
                                credentials.password.as_bytes(),
                                password_hash.as_str(),
                            )
                            .is_ok();
                        Ok((valid && credentials.username == username)
                            .then(|| "demo-user".to_owned()))
                    })
                    .await
                    .map_err(|_| Error::internal("Verifier unavailable"))?
                }
            },
            move |id| {
                let username = user_name.clone();
                async move {
                    Ok((id == "demo-user").then(|| {
                        let mut user = AuthUser::new(id);
                        user.username = Some(username);
                        user.roles = vec!["USER".into()];
                        user
                    }))
                }
            },
        )?;
        api.register_with(PluginOptions::new("auth").prefix("/auth"), auth_routes)?;
        api.register_with(PluginOptions::new("private"), |private| {
            require_auth(private)?;
            private.get("/orders", async |_, reply| reply.json(json!([])))?;
            private.register_with(PluginOptions::new("admin"), |admin| {
                authorize::<AuthUser, _>(admin, |user| user.has_role("ADMIN"));
                admin.get("/admin", async |_, reply| {
                    reply.json(json!({"allowed": true}))
                })?;
                Ok(())
            })?;
            Ok(())
        })?;
        Ok(())
    })?;
    app.listen("127.0.0.1:3000").await?;
    Ok(())
}
