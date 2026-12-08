# Architecture and extension design

The public `rustify-web` crate re-exports the native core. Registration is mutable and fallible; serving consumes the application and shares its immutable graph across connections. Function handlers and plugin registration functions are the main API. Framework code forbids unsafe Rust through workspace lints.

`application.rs` owns method-specific Matchit routers, routes, and plugin registration. `plugin.rs` restricts registration to one scope. `scope.rs` holds parent links, local services, hook collections, and error renderers. `route.rs` stores each handler alongside source metadata and a scope ID, keeping runtime routing and introspection aligned. `hooks.rs` defines owned callback types and contexts. `lifecycle.rs` runs the request pipeline, errors, and application hooks. `request.rs` owns bounded input and request-local extensions; `reply.rs` serializes response bytes. `schema.rs` compiles offline validators at registration and enforces request/response contracts. `body.rs` holds demand-driven streams and SSE encoding; `transport.rs` owns local lifecycle guards and network deadlines; `server.rs` adapts HTTP/1, optional HTTP/2, and TLS connections; `inject.rs` adapts in-memory requests to the same dispatcher.

## Registration and state

The root is scope 0. Each plugin creates a child with a composed static prefix. Registration snapshots the graph and routing tables, runs the callback, and commits only on success; errors and unwind panics restore the snapshot. Registration dependencies must already be visible. Required service types are validated against the final graph before serving or injection. See [plugins.md](plugins.md) for detailed visibility and rollback rules.

Requests retain immutable Arc-backed service layers resolved from root to route scope. Lookups search child-first; hooks execute ancestor-first. Resolving from the completed graph allows late parent declarations to reach existing descendants. Application services intentionally shared through Arc retain shared identity. Request-local mutable values use HTTP Extensions. Request::context() additionally shares a typed local store with send/error hooks; it does not expose input headers in those contexts. The server supplies the direct TCP peer to Request::peer_addr(), while injection can simulate a peer explicitly.

## Current request lifecycle

Route/scope selection → parameter decoding → OnRequest → PreParsing → bounded body collection or explicit input-stream handoff → PreValidation → schema validation → PreHandler → handler (including explicit JSON parsing and response serialization) → on_send → final response contract validation → framing normalization → dispatcher completion event.

Errors run timeout observers when applicable, then error observers, then the nearest scoped error renderer. Newly rendered errors run on_send once unless send processing already failed. Observers and error sends have bounded recovery budgets; they cannot recursively trigger the same send chain. Unread request bodies cause connection closure. Hyper owns header parsing and protocol errors before dispatch.

OnReady and OnListen run once per registered application hook before accepting connections. OnClose runs child-first after draining/cancelling connections, with a bounded cleanup phase. Injection deliberately runs only the request lifecycle.

The dispatcher completion event still precedes HTTP transmission. Phase 5 adds scoped synchronous local transport observations for body consumption and cancellation, plus tracked WebSocket task termination. BodyComplete does not prove a socket flush or remote receipt. Pre-serialization payload interception remains future work. See [transport.md](transport.md).

## Subsequent extension points

- **Schema evolution:** route records now retain compiled request and status-specific response validators. Reply validates JSON values before encoding; the dispatcher checks final bytes after hooks. Future schema registries or custom validators must preserve offline resolution and scoped ownership. See [schemas.md](schemas.md).
- **Payloads and transport:** buffered responses retain their byte body; streaming responses carry a single-consumption source in an internal extension. Network adaptation polls it under flow control. Input streams are explicit route declarations. Preserve separation between dispatch and Hyper and test actual wire behavior.
- **Inspection:** manifest version 4 reports actual local scopes, hooks, services, dependencies, route ownership, enforced request/response contracts, streaming input, and transport observer counts. Future security metadata needs explicit declarations; never infer authentication from a hook's presence. CLI consumers must reject unsupported versions.
- **MCP:** optional integration with explicitly exposed tools and independent authorization. REST registration must not expose business functions to agents automatically.

All future APIs must arrive with real behavior and tests. Keep feature-gated protocol capabilities and their limitations explicit.

## Optional security package

`rustify-security` installs scoped hooks for CORS, bearer verification/authorization, cookie jars, sessions, and rate limiting. `rustify-web` re-exports it only with the `security` feature. Cookie cryptography dependencies stay outside core. Session and rate-limit storage traits allow external adapters; the supplied memory stores have bounded capacity and process-local semantics. See [security.md](security.md).

## Optional application ecosystem package

`rustify-ecosystem` contains independently feature-gated SQLite/SQLx, Tokio job, memory cache, and MiniJinja template integrations. `rustify-web` forwards their feature flags and offers the `ecosystem` bundle. Construction and plugin registration perform no database I/O or task spawning. Database readiness includes migration validation; child job scopes close before parent pools. Cache and job state is process-local. The adapters reuse existing typed services and hooks without changing dispatch or manifest semantics. See [ecosystem.md](ecosystem.md) for ownership, deadlines, persistence, and consistency limits.

## Optional tooling package

`rustify-tooling` owns shared offline manifest validation, strict/explicit-partial OpenAPI export, capability-contained static assets, and explicitly authorized local MCP stdio tools. `rustify-web` forwards independent feature flags; `rustify-cli` links the OpenAPI subset and adds scaffolding; its optional `sql` feature enables database tooling. The SSR example composes existing template and reply APIs. These additions do not change manifest version 4 or the core dispatcher. See [tooling.md](tooling.md) for mapping limits, filesystem ownership, and the MCP trust boundary.

The CLI's `fmt` command delegates Rust source formatting to the installed
`cargo fmt` (workspace) or `rustfmt` (files/stdin), preserving project configuration
and child diagnostics. It requires no formatter library in the HTTP runtime.

## Optional SQL package and proposed extensions

`rustify-sql` owns the portable SQL API and optional framework lifecycle adapter; `rustify-sql-macros` parses templates and generates mapping/write implementations. SQLx supplies drivers, pooling and migrations. `rustify-web` forwards SQL driver features without enabling them by default. See [sql.md](sql.md) for checked-query syntax, portable types and backend limits.

The [unified framework extension roadmap](unified-framework-roadmap.md) describes proposed resources, messaging and application-service integrations. Future adapters must reuse scoped services and lifecycle hooks and retain independent feature flags. Module names in that proposal are design directions, not existing exports.

## Optional S3 storage

`rustify-ecosystem` owns the independent `s3` feature, re-exported by
`rustify-web::s3`. It wraps the Apache `object_store` S3 adapter with explicit
configuration, lazy file handles, bounded buffered transfers, and sanitized
diagnostics. Registration installs a scoped client without network I/O or worker
tasks. The existing `ecosystem` bundle does not enable S3. See [S3 storage](s3.md)
for credentials, endpoint support, listing behavior, and limits.

## Optional browser-session authentication

The separate `session-auth` feature in `rustify-security`, re-exported by
`rustify-web::session_auth`, composes existing cookies, sessions, and scoped
authorization with explicit verifier/user-lookup callbacks and synchronizer-token
CSRF protection. Endpoints require explicit registration. Login invalidates the
old ID before creating fresh authentication data, and every authenticated request
reloads its current public identity. No dispatcher or manifest semantics change.
See [session authentication and PrimalJS](session-auth.md).
