# Transport and streaming — Phase 5

Phase 5 adds demand-driven bodies, SSE, optional HTTP/2 and Rustls TLS, HTTP/1.1 WebSockets, bounded multipart parsing, and local transport observers. Buffered handlers keep their existing Request/Reply API. Enable optional capabilities on `rustify-web` (or on `rustify-core` when using it directly).

| Public crate feature | Capability |
| --- | --- |
| Default | HTTP/1.1, streaming bodies, SSE, transport observers |
| `http2` | HTTP/2 prior knowledge and, with TLS, ALPN negotiation |
| `tls` | Rustls serving and PEM configuration |
| `websocket` | HTTP/1.1 WebSocket upgrades |
| `multipart` | Incremental multipart/form-data parsing |
| `transport` | All four optional features above (`rustify-web` convenience feature) |

No HTTP/3, h2c Upgrade negotiation, WebSocket-over-HTTP/2 extended CONNECT, WebSocket compression, automatic certificate renewal, or automatic upload persistence is included.

## Streaming input

Declare `Route::new(...).stream_body()` to skip dispatcher body collection. OnRequest and PreParsing still run before input is exposed; PreValidation, request metadata schemas, PreHandler, and the handler then receive the request with a stream available through `take_body_stream()`.

```rust,ignore
use futures_util::StreamExt;
app.route(Route::new(Method::POST, "/count", async |mut request: Request, reply: Reply| {
    let mut stream = request.take_body_stream()?;
    let mut bytes = 0;
    while let Some(chunk) = stream.next().await {
        bytes += chunk?.len();
    }
    reply.json(json!({ "bytes": bytes }))
}).stream_body())?;
```

The input stream is owned, Send, and consumed once. `body()` remains empty for these routes, and `json()` does not collect streaming input. Body limits apply to declared sizes and consumed chunks. A handler that stops reading early has not validated unread input; propagate read errors and consume the input required by your application. Request trailers are not exposed by the byte stream.

Streaming HTTP/1 requests conservatively close the connection after the response, even when fully consumed, to avoid unsafe reuse after partial reads. HTTP/2 retains the connection and lets Hyper manage each stream independently. Dropping an input stream releases its buffers. The framework does not create background producer tasks.

A streaming request cannot declare a buffered JSON body schema; registration fails transactionally. Path/query/header schemas still run. The request deadline covers stream reads performed during hooks/handler execution. If a handler transfers input into a response stream, later reads instead follow response/transport deadlines.

## Streaming output and SSE

`Reply::stream(source)` accepts a Send + 'static stream of `Result<Bytes>`. Hyper polls the source as downstream capacity permits. Sources must themselves avoid unbounded queues or independently spawned producers; framework backpressure cannot constrain arbitrary application allocations.

For compatibility, `Response` remains `http::Response<Bytes>`. Streaming responses carry their source in an internal extension and have an empty buffered `body()`. Use `ResponseExt::is_streaming()` to distinguish them and `take_body_stream()` to take either the stream or a buffered payload as one chunk. Send hooks see headers and the stream handle, not collected bytes. To replace streamed content, take/drop the old stream first or replace the whole response. Cloning HTTP extensions does not duplicate a stream: its source can only be taken once.

The dispatcher removes Content-Length from streamed output; Hyper selects HTTP/1 chunked framing or HTTP/2 DATA frames. HEAD drops the source without polling and emits no guessed length. Bodyless statuses discard their sources. Buffered response framing remains unchanged.

An applicable JSON response contract rejects streaming output before headers are sent, including streams added by send hooks. It cannot validate a complete JSON document incrementally. Use buffered JSON responses for those contracts, or a separately designed event/message contract at the application layer.

`Reply::sse` accepts a stream of `Result<SseEvent>`. It sets text/event-stream and supplies Cache-Control: no-cache unless the application already selected a cache policy. Data newlines are encoded as separate data lines. Event names and IDs reject CR/LF/NUL; retry intervals are integer milliseconds. `SseEvent::comment("heartbeat")` emits a comment event. Add heartbeat events to long-lived sources to stay within idle deadlines; no automatic heartbeat task or event replay store is installed.

Once headers have been returned, stream errors and idle expiry terminate the body/connection or HTTP/2 stream. They cannot be turned into a new JSON error response or rerun send/error hooks. Stream polling panics are contained as body errors, although the process panic hook may still log application data.

## Injection

`inject().send()` collects finite streamed output under a size bound (default Config::body_limit) and an additional request_timeout collection budget. Override the size with `.response_limit(bytes)`. Collection errors, oversize output, and collection timeouts return Err; ordinary dispatcher errors still return HTTP responses.

Use `send_stream()` for infinite sources or chunk-level tests, then take the body stream. The caller owns cancellation and deadlines for that stream. A collected injection response retains the original response headers; it does not invent a wire Content-Length. Buffered `ResponseExt::json/text` helpers reject uncollected streams.

Injection does not exercise HTTP parsing, TLS, protocol negotiation, WebSocket upgrades, or transport observers. Real-socket tests cover those separately.

## HTTP/2 and TLS

With `http2`, cleartext `serve/listen` accepts HTTP/1.1 or the HTTP/2 prior-knowledge preface. The h2c HTTP Upgrade mechanism is not supported. HTTP/2 limits concurrent streams per connection to Config::max_http2_streams (default 128) and header-list size to 32 KiB. Connection-specific framing headers are removed from HTTP/2 responses.

With `tls`, load PEM bytes using `TlsConfig::from_pem(certificates, key)`, then use `listen_tls(address, config)` or `serve_tls(listener, config, shutdown)`. The helper uses an explicit AWS-LC Rustls provider, safe default protocol versions, and no client authentication. It advertises h2 when compiled, followed by http/1.1. The negotiated ALPN is enforced; clients without ALPN use HTTP/1.1.

Use `TlsConfig::new(rustls::ServerConfig)` for custom trust, client authentication, or certificate resolution. ALPN must explicitly contain only compiled HTTP protocols. Loading/configuration errors redact key material. Keep private keys outside source control; the framework does not reload or renew certificates. The AWS-LC provider may require native build tools on your platform.

TLS handshakes have a separate deadline, consume a connection permit, and are canceled on shutdown. The direct TCP peer identity remains available over TLS; forwarded headers are still untrusted.

## WebSockets

Call `request.websocket(options, callback)` from a GET handler after authentication and Origin checks. It requires a real HTTP/1.1 upgrade, a valid 16-byte WebSocket key, version 13, and appropriate upgrade headers. An optional selected subprotocol must have been offered by the client. The callback is launched only after scoped send hooks preserve a valid handshake; modifying required handshake headers or framing rejects the upgrade.

`WebSocketOptions` defaults to a 1 MiB maximum inbound message, 256 KiB maximum inbound frame, 60-second operation timeout, and no subprotocol. The implementation uses Tokio Tungstenite with bounded write buffering and no compression. `recv`, `send`, and `close` are fallible async operations. Ping/pong and protocol framing are handled by Tungstenite; applications own message-level authorization and validation.

Upgrade callback futures remain owned by the connection task and retain its connection permit. On server shutdown, callbacks are canceled and sockets dropped; this bounds cleanup but does not guarantee a WebSocket close-frame exchange. Applications can use `close()` during normal operation. Uncooperative synchronous user code remains non-preemptible. The framework neither spawns untracked callback tasks nor retries failed messages.

CORS is not a WebSocket Origin policy: browsers do not perform a normal CORS preflight for a WebSocket. Explicitly validate Origin and credentials for browser-facing endpoints, especially when cookies authenticate users. Injection cannot simulate a successful upgrade.

## Multipart uploads

Declare a streaming request route and call `request.multipart(MultipartOptions)`. Defaults cap the whole parsed input and each field at 1 MiB, and the count at 128 fields. Config::body_limit also applies, so the smaller effective limit wins. Multipart requires a boundary-bearing multipart/form-data Content-Type; boundary length is limited to 70 bytes.

Use `next_field().await?`, then `field.chunk().await?` for incremental processing. `field.bytes()` collects one field within its configured limit. Consume or drop a field before requesting the next one. Malformed data returns 400, unsupported/missing content type returns 415, and size/count overflow returns 413 when propagated through the handler. Limits continue to apply when the parser skips an unread field.

Names, filenames, and MIME types are untrusted metadata. Filenames are never resolved into filesystem paths by Rustify. Dropping the parser releases buffers; no temporary files are created, so there are no framework upload files to clean up. If an application writes chunks to disk or object storage, it owns naming, permissions, atomic publication, and cleanup after cancellation/error.

## Deadlines, cancellation, and observation

| Setting | Default | Meaning |
| --- | --- | --- |
| `request_timeout` | 30 s | Hooks, handler, and reads before returning a response |
| `header_timeout` | 10 s | Initial protocol preface bytes and HTTP/1 header parsing |
| `stream_idle_timeout` | 30 s | Pending response-source polling; heartbeat sources should emit more frequently |
| `transport_idle_timeout` | 60 s | Idle transport reads and stalled writes/flushes |
| `tls_handshake_timeout` | 10 s | TLS handshake, before HTTP handling |
| `shutdown_timeout` | 30 s | Connection drain, then separately application close hooks |
| `max_http2_streams` | 128 | Concurrent HTTP/2 streams per connection |

Traffic resets the connection read-idle deadline; pending writes have their own idle budget. These are not total response-duration limits. HTTP/2 flow control can stop polling one response while another stream keeps the connection active; there is no independent total lifetime limit for such a stalled stream. Concurrency and shutdown limits still apply. Synchronous work cannot be interrupted by Tokio timeouts.

`on_transport` registers a synchronous scoped callback taking HookContext and TransportEvent. Keep it short and nonblocking; panics are contained. Callbacks run ancestor-first and expose safe context plus request-local extension handles:

- `BodyComplete`: Hyper consumed the body (or it was empty). This is not confirmation of a socket flush, peer receipt, or application processing.
- `RequestAborted`: dispatch was dropped before it returned a response, for example on disconnect or forced shutdown.
- `ResponseAborted`: a response body failed or was dropped before completion.
- `WebSocketClosed`: the tracked upgrade callback ended, including cancellation or failed upgrade completion; it does not assert a clean close handshake.

Each request guard reports one terminal observation. A request that already returned an HTTP error response normally reports BodyComplete when that body is consumed. Not every TCP reset is distinguishable after Hyper has consumed all bytes. TLS/protocol errors before dispatch have no route context and therefore no request transport callback. Dispatcher timing logs remain separate from these observations.

Shutdown stops acceptance, starts HTTP graceful shutdown, cancels upgrade callbacks, and aborts remaining connection tasks at the drain deadline. Hyper HTTP/2 stream futures use a server-owned executor; remaining futures are canceled and joined before scoped OnClose hooks. External cancellation of the serve future is not a substitute for the explicit shutdown path and does not guarantee OnClose execution.

## Manifest and compatibility

Manifest version 4 adds `streaming_body` to route metadata and transport observer counts to scopes. The CLI accepts versions 1–4 and compiles contracts offline, rejecting incompatible streaming-body/JSON-schema declarations. It does not run a transport or infer streaming responses from application code. Old manifest fields retain their meanings; consumers must reject versions they do not support.

Public buffered responses remain compatible, but exhaustive Config/metadata struct literals need the new fields (prefer `..Config::default()`). Request now owns an optional Send stream and is not generally Sync. Pre-serialization payload interception remains future work.

## Example

```sh
cargo run -p rustify-web --features transport --example transport
curl -N http://127.0.0.1:3000/events
curl http://127.0.0.1:3000/stream
curl -X POST --data-binary 'hello' http://127.0.0.1:3000/count
curl -F 'note=hello' http://127.0.0.1:3000/upload
```

The example also exposes `/ws` as a local echo endpoint with explicit browser Origin checks. Set both RUSTIFY_TLS_CERT and RUSTIFY_TLS_KEY to PEM file paths to run it over HTTPS; otherwise it uses cleartext loopback. The example is not an authentication service or upload store.

Implementation dependencies: [Hyper/Hyper-util](https://docs.rs/hyper-util/latest/hyper_util/server/conn/auto/index.html), [Tokio Rustls](https://docs.rs/tokio-rustls/latest/tokio_rustls/), [Tokio Tungstenite](https://docs.rs/tokio-tungstenite/0.26.2/tokio_tungstenite/), and [Multer](https://docs.rs/multer/3.1.0/multer/). No performance or security-audit claim is made.
