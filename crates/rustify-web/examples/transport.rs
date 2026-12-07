use futures_util::{StreamExt, stream};
use rustify_web::{Bytes, MultipartOptions, TlsConfig, WebSocketOptions, prelude::*};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    let mut app = Rustify::new();
    app.get("/", async |_, reply| {
        reply.text("Rustify transport example")
    })
    .unwrap();
    app.get("/stream", async |_, reply| {
        reply.stream(stream::iter([
            Ok(Bytes::from_static(b"first\n")),
            Ok(Bytes::from_static(b"second\n")),
        ]))
    })?;
    app.get("/events", async |_, reply| {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        reply.sse(stream::unfold(
            (interval, 0u64),
            |(mut interval, count)| async move {
                interval.tick().await;
                let event = SseEvent::new(format!("tick {count}")).id(count.to_string());
                Some((event, (interval, count + 1)))
            },
        ))
    })?;
    app.route(
        Route::new(
            Method::POST,
            "/upload",
            async |mut request: Request, reply: Reply| {
                let mut multipart = request.multipart(MultipartOptions::default())?;
                let mut fields = 0;
                let mut bytes = 0;
                while let Some(mut field) = multipart.next_field().await? {
                    fields += 1;
                    while let Some(chunk) = field.chunk().await? {
                        bytes += chunk.len();
                    }
                }
                reply.json(json!({"fields": fields, "bytes": bytes}))
            },
        )
        .stream_body(),
    )?;
    app.route(
        Route::new(
            Method::POST,
            "/count",
            async |mut request: Request, reply: Reply| {
                let mut body = request.take_body_stream()?;
                let mut bytes = 0;
                while let Some(chunk) = body.next().await {
                    bytes += chunk?.len();
                }
                reply.json(json!({"bytes": bytes}))
            },
        )
        .stream_body(),
    )?;
    app.get("/ws", async |mut request, _| {
        // Local echo demo: reject browser origins from other hosts. Add real auth for private data.
        if request.headers().get_all("origin").iter().count() > 1
            || request.headers().get("origin").is_some_and(|origin| {
                ![
                    "http://localhost:3000",
                    "http://127.0.0.1:3000",
                    "https://localhost:3000",
                    "https://127.0.0.1:3000",
                ]
                .iter()
                .any(|allowed| origin == allowed)
            })
        {
            return Err(Error::new(
                StatusCode::FORBIDDEN,
                "DEMO_ORIGIN",
                "Origin denied",
                "Use the local example origin.",
            ));
        }
        request.websocket(WebSocketOptions::default(), async |mut socket| {
            while let Ok(Some(message)) = socket.recv().await {
                if message.is_close() {
                    let _ = socket.close().await;
                    break;
                }
                if (message.is_text() || message.is_binary()) && socket.send(message).await.is_err()
                {
                    break;
                }
            }
        })
    })?;
    app.on_transport(|context, event| {
        tracing::debug!(
            request_id = context.request_id,
            ?event,
            "local transport observation"
        )
    });
    match (
        std::env::var("RUSTIFY_TLS_CERT"),
        std::env::var("RUSTIFY_TLS_KEY"),
    ) {
        (Ok(cert), Ok(key)) => {
            let tls = TlsConfig::from_pem(&std::fs::read(cert)?, &std::fs::read(key)?)?;
            app.listen_tls("127.0.0.1:3000", tls).await
        }
        (Err(std::env::VarError::NotPresent), Err(std::env::VarError::NotPresent)) => {
            app.listen("127.0.0.1:3000").await
        }
        _ => Err(Error::internal(
            "Set both RUSTIFY_TLS_CERT and RUSTIFY_TLS_KEY, or neither",
        )),
    }
}
