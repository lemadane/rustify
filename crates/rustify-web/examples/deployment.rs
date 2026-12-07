use rustify_web::prelude::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

async fn termination() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter("info")
        .init();
    let delay: u64 = std::env::var("RUSTIFY_DRAIN_DELAY_SECONDS")
        .unwrap_or_else(|_| "1".into())
        .parse()?;
    if delay > 60 {
        return Err("drain delay must be at most 60 seconds".into());
    }
    let ready = Arc::new(AtomicBool::new(false));
    let mut app = Rustify::with_config(Config {
        shutdown_timeout: Duration::from_secs(5),
        ..Config::default()
    })?;
    let startup = ready.clone();
    app.add_application_hook(ApplicationHook::OnReady, move |_| {
        let ready = startup.clone();
        async move {
            ready.store(true, Ordering::Release);
            Ok(())
        }
    });
    app.add_application_hook(ApplicationHook::OnClose, |_| async {
        tracing::info!(event = "application_closed", "Application cleanup complete");
        Ok(())
    });
    app.get("/health/live", async |_, reply| {
        reply.json(json!({"live": true}))
    })?;
    let health = ready.clone();
    app.get("/health/ready", move |_, reply| {
        let is_ready = health.load(Ordering::Acquire);
        async move {
            reply
                .status(if is_ready {
                    StatusCode::OK
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                })
                .json(json!({"ready": is_ready}))
        }
    })?;
    let business = ready.clone();
    app.get("/", move |_, reply| {
        let is_ready = business.load(Ordering::Acquire);
        async move {
            if !is_ready {
                return reply
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .json(json!({"error": "draining"}));
            }
            reply.json(json!({"service": "rustify", "status": "ok"}))
        }
    })?;
    let address = std::env::var("RUSTIFY_LISTEN").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(address).await?;
    let shutdown = async move {
        termination().await;
        ready.store(false, Ordering::Release);
        tracing::info!(event = "draining", "Readiness disabled");
        // Allow a proxy/orchestrator to observe readiness before stopping accepts.
        tokio::time::sleep(Duration::from_secs(delay)).await;
    };
    app.serve(listener, shutdown).await?;
    Ok(())
}
