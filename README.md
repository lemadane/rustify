# Rustify

<p align="center">
  <img src="assets/branding/rustify-lobster.png" alt="Rustify's smiling orange lobster mascot with raised claws" width="280">
</p>

**Built for humans. Engineered for AI agents. Powered by Rust.**

Rustify is a native, function-first Rust web framework inspired by Fastify. It runs directly on Tokio and Hyper; there is no JavaScript runtime, Axum, or Actix dependency.

This repository implements the Phase 1 HTTP foundation, Phase 2 plugin/scoped-hook system, Phase 3 schema contracts, optional Phase 4 security plugins, Phase 5 transport support, Phase 6 tooling/integrations, the selected Phase 8 application integrations, and Phase 7/9 release and maintenance foundations in Rust Edition 2024 (Rust 1.94+). It is an early framework, not an audited production release. Local workload baselines and release checks are documented in [release readiness](docs/release/README.md); no comparative performance claim is made. Package names are provisional and nothing has been published to crates.io.

## What works

- HTTP/1.1 server with optional HTTP/2 and TLS; GET, POST, PUT, PATCH, DELETE, HEAD, and OPTIONS registration.
- Async function handlers, path parameters, repeated query parameters, headers, bounded byte bodies, and typed JSON deserialization.
- JSON, text, HTML, and byte responses, custom status codes, and headers.
- Central error rendering, stable diagnostic codes, typed application services, and structured Tracing events.
- Body/header/request deadlines, connection limits, and bounded graceful shutdown.
- Transactional plugins, nested scopes/prefixes, inherited typed services, dependencies, and scoped error handlers.
- Async request, send, error/timeout, and application startup/shutdown hooks.
- Demand-driven request/response streams, SSE, optional WebSockets and multipart uploads.
- Local transport completion/abort observations and bounded connection cleanup.
- In-process request injection sharing the network dispatcher.
- Compiled JSON Schema validation for bodies, path/query parameters, and headers; status-specific response contracts.
- Schema-checked JSON serialization and response decoding helpers for injection tests.
- Registration-derived route manifests, source locations, JSON Schemas, and an inspection CLI.

CORS, bearer authentication/authorization, signed cookies, sessions, and rate limiting are available through the optional `security` feature. See [the security guide](docs/security.md). Streaming and SSE are available by default; the optional `transport` feature enables HTTP/2, Rustls TLS, WebSockets, and multipart parsing. See [the transport guide](docs/transport.md) for lifecycle observations and protocol limits. Pre-serialization payload hooks remain future work. See [the roadmap](docs/roadmap.md).

SQLite pools and migrations, bounded background jobs, an expiring memory cache, and MiniJinja HTML templates are available through the optional `ecosystem` feature (or individual `sqlite`, `jobs`, `cache`, and `templates` features). See [the ecosystem guide](docs/ecosystem.md) and run `cargo run -p rustify-web --features ecosystem --example sqlite_app`. Phase 7 release infrastructure and baseline evidence are available; publication gates remain open.

OpenAPI export, static files, CLI scaffolding/diagnostics, native SSR, and optional explicit MCP tools are implemented. See [the tooling guide](docs/tooling.md) for feature flags and supported mappings/transports.

## Run an example

Install a Rust toolchain supporting Edition 2024, then from this workspace:

```sh
cargo run -p rustify-web --example hello
curl http://127.0.0.1:3000/
curl http://127.0.0.1:3000/hello/Lem
```

The example listens on loopback port 3000 and drains connections on Ctrl-C or Unix SIGTERM.

For a local application, alias the public crate (adjust the path):

```toml
[dependencies]
rustify = { package = "rustify-web", path = "../Rustify/crates/rustify-web" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use rustify::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let mut app = Rustify::new();
    app.get("/", async |_request, reply| {
        reply.json(json!({ "message": "Hello World" }))
    })?;
    app.listen("127.0.0.1:3000").await
}
```

Named handlers work without framework macros:

```rust
use rustify::prelude::*;

async fn get_user(request: Request, reply: Reply) -> Result<Response> {
    reply.json(json!({ "id": request.param("id")?, "name": "Lemuel" }))
}

fn application() -> Result<Rustify> {
    let mut app = Rustify::new();
    app.get("/users/{id}", get_user)?;
    Ok(app)
}
```

## Test without a socket

```rust
use rustify::prelude::*;

#[tokio::test]
async fn health() -> Result<()> {
    let mut app = Rustify::new();
    app.get("/health", async |_, reply| reply.text("ok"))?;
    let response = app.inject().get("/health").send().await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.body(), "ok");
    Ok(())
}
```

HTTP errors are returned as responses; malformed injection configuration returns `Err`. Injection bypasses HTTP wire parsing and connection management. Real-socket tests cover those separately.

## Inspect a running application's configuration offline

The application exports its actual registrations before listening. No source scanning, inferred authentication flags, or automatic business-tool exposure is involved.

```sh
mkdir -p .rustify
cargo run -p rustify-web --example users -- .rustify/architecture.json
cargo run -p rustify-cli -- inspect --manifest .rustify/architecture.json --json
cargo run -p rustify-cli -- routes --manifest .rustify/architecture.json --json
cargo run -p rustify-cli -- schema --manifest .rustify/architecture.json --json
cargo run -p rustify-cli -- validate --manifest .rustify/architecture.json --json
```

The `users` example generates user responses with a shared counter; it does not persist users. Without a manifest argument it serves `POST /users`:

```sh
cargo run -p rustify-web --example users
curl -i http://127.0.0.1:3000/users -H 'Content-Type: application/json' -d '{"name":"Lemuel"}'
```

Typed schema declarations use `schemars = "1"` and `#[derive(JsonSchema)]`; raw JSON schemas are also supported. Contracts compile during registration and are enforced before handlers and on response output. Handlers still perform business validation. See [schema validation and response contracts](docs/schemas.md).

## Plugins and hooks

```rust
app.register_with(PluginOptions::new("users").prefix("/api"), |plugin| {
    plugin.add_hook(Hook::PreHandler, async |request| {
        // Explicit request checks can return Err or HookOutcome::Respond.
        Ok(request.into())
    });
    plugin.get("/users", async |_, reply| reply.json(json!([])))?;
    Ok(())
})?;
```

Child services and hooks do not leak into parent or sibling scopes. Run `cargo run -p rustify-web --example plugins` for public/protected routes and an inherited service. Read [the plugin and lifecycle guide](docs/plugins.md) for callback order, dependency visibility, recovery budgets, and supported stages.

## Workspace and documentation

| Crate | Responsibility |
| --- | --- |
| `rustify-web` | Public re-exports, prelude, runnable examples |
| `rustify-core` | Application, routing, requests, responses, server, injection, metadata |
| `rustify-ecosystem` | Optional SQLite/migrations, jobs, cache, and templates |
| `rustify-security` | Optional scoped security plugins and storage interfaces |
| `rustify-tooling` | Optional OpenAPI, contained static files, and explicit MCP tools |
| `rustify-cli` | Rust formatting, manifest inspection, OpenAPI export, diagnostics, scaffolding, and optional SQL tooling |
| `rustify-sql` | Optional SQL-first pools, queries, transactions, mapping, and migrations |
| `rustify-sql-macros` | SQL templates, files, and struct mapping/write derives |

- [OpenAPI, static files, CLI scaffolding, SSR, and MCP](docs/tooling.md)
- [SQLite, migrations, jobs, cache, and templates](docs/ecosystem.md)
- [Transport, streaming, TLS, WebSockets, and uploads](docs/transport.md)
- [Security plugins, cookies, sessions, and rate limits](docs/security.md)
- [Schema validation and response contracts](docs/schemas.md)
- [Plugins, scoped services, and lifecycle hooks](docs/plugins.md)
- [API and HTTP semantics](docs/api.md)
- [Architecture and extension design](docs/architecture.md)
- [Resource limits, logging, and deployment](docs/operations.md)
- [Testing and contributing](CONTRIBUTING.md)
- [Phases 1–9: roadmap, status, and completion criteria](docs/roadmap.md)
- [Unified framework extension roadmap: current support and E1–E7](docs/unified-framework-roadmap.md)
- [Fastify reference review](docs/fastify-reference.md)

## Validate the workspace

Format an application from the terminal with `rustify fmt`, or use
`rustify fmt --check` in CI. This command uses the installed `cargo fmt`/`rustfmt`
and respects project formatting configuration. See [CLI formatting](docs/tooling.md#rust-code-formatting)
for installation, individual files, and stdin support.

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
```

MIT licensed. Rustify is independent of the Fastify project. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES).

See [maintenance and compatibility](docs/maintenance/README.md), [upgrade guidance](docs/maintenance/upgrading.md), and [deployment recipes](docs/maintenance/deployment.md). The runnable deployment example has readiness/liveness and bounded SIGTERM draining.

## SQL-first database access

The optional [Rustify SQL API](docs/sql.md) adds bound SQL templates, row/insert/update derives, transaction/savepoint helpers, batched inserts, migrations and SQL CLI tooling. Enable `rustify-web/sql`, adding `sql-postgres` or `sql-mysql` as needed. Run `cargo run -p rustify-web --example sql --features sql` for SQLite.
