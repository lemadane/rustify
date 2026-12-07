# Operations and resource controls

| Setting | Default | Coverage |
| --- | --- | --- |
| `body_limit` | 1 MiB | All request bodies, including streamed/chunked input |
| `request_timeout` | 30 seconds | Body collection, request hooks, handler, and normal send hooks |
| `header_timeout` | 10 seconds | Protocol preface and HTTP/1 header read deadline |
| `shutdown_timeout` | 30 seconds | Each of connection drain and subsequent close-hook phase |
| `max_connections` | 1024 | Accepted connections, including TLS handshakes and upgrades |
| `transport_idle_timeout` | 60 seconds | Idle transport reads and stalled writes/flushes |
| `stream_idle_timeout` | 30 seconds | Pending response stream polling |
| `tls_handshake_timeout` | 10 seconds | TLS handshakes |
| `max_http2_streams` | 128 | Concurrent streams per HTTP/2 connection |

All limits must be positive. Header buffering is capped at 32 KiB. Oversized declared bodies are rejected early and actual chunks are bounded independently. Body overflow returns 413; request deadline expiration returns 408. Malformed requests, body overflow, and request timeout close the HTTP connection to avoid reusing partially consumed input. Hyper owns protocol framing errors and may close a connection without a structured framework response.

Limits bound raw body bytes, not allocations made by parsing or user handlers. Buffered routes retain their existing behavior; explicit streaming routes consume input incrementally. Body-schema routes also retain parsed JSON values. Response streams are demand-driven, with source and transport idle deadlines; there is no total response size/lifetime limit. HTTP/2 flow control can stall an individual response while another keeps its connection active. See [transport.md](transport.md) for backpressure, cancellation, and deadline boundaries. Application-created buffers, queues, files, and background tasks remain application-owned.

Error observers and error-response send hooks receive separate bounded recovery budgets, so handling an error can exceed the original request deadline. See [plugins.md](plugins.md) for exact budgets. Timeouts are cooperative Tokio cancellation. A CPU-bound loop, blocking work, synchronous schema validation, or serialization cannot be preempted; use appropriate blocking/CPU workers with explicit admission controls. Dropping a timed-out handler future does not undo external side effects or cancel independently spawned tasks.

`listen` binds an address and installs Ctrl-C and Unix SIGTERM shutdown handling. To own signal handling or pre-bind port zero, use `serve(TcpListener, shutdown_future)`. Shutdown stops accepts and drops the listener, asks Hyper to disable keep-alive and drain active requests, waits up to `shutdown_timeout`, then aborts and joins remaining connection tasks. OnClose hooks run after connection tasks finish, child scope before parent, under a separate shutdown_timeout budget. Applications can clean up owned background jobs/services there. OnReady and OnListen run before the accept loop; see [the lifecycle guide](plugins.md).

Tracing emits a process-local incrementing request ID, method, matched route template, HTTP status, and dispatcher elapsed microseconds. It never logs query strings, raw parameter values, headers, or bodies. No global subscriber is installed by the library; configure one in the application. The examples use JSON `tracing-subscriber` output. This is request-level observability, not full lifecycle tracing or network delivery timing. Application logging and the default Rust panic hook can expose data independently.

Optional Phase 4 plugins provide authentication/authorization, CORS, signed cookies, sessions, and rate limiting; see [security.md](security.md). Rustls TLS is available with the `tls` feature; automatic proxy trust configuration remains unavailable. Built-in stores are bounded and process-local; multi-replica coordination requires an external store implementation. Bind to loopback by default as in the examples, and explicitly choose your deployment boundary. Forwarded headers are exposed as ordinary untrusted headers and do not determine a trusted client IP. HTML output is not escaped, and decoded path parameters must not be used as unchecked filesystem paths. Core does not install an inspection HTTP endpoint or expose manifests to remote clients.

Before a production release, review dependencies and threat models, fuzz HTTP/application boundaries, add load and memory tests, and validate target deployment shutdown behavior. This repository makes no security-audit or performance certification claim.
