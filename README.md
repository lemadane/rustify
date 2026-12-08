<p align="center">
  <img src="assets/branding/rustify-lobster.png" alt="Robbie the Lobster, Rustify's smiling orange mascot with raised claws" width="280">
</p>

<h1 align="center">Rustify</h1>

<p align="center"><strong>Built for humans. Engineered for AI agents. Powered by Rust.</strong></p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#features">Features</a> ·
  <a href="#cli-tooling">CLI</a> ·
  <a href="#examples">Examples</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

Rustify is a native, function-first Rust web framework inspired by Fastify. Build APIs with async functions, scoped plugins, explicit schema contracts, and optional application services. Rustify runs directly on **Tokio and Hyper**, with no JavaScript runtime, Axum, or Actix dependency.

Meet **Robbie the Lobster**, Rustify's mascot and a friendly companion to Rust's crab.

**Requirements:** Rust **1.94+**, Edition **2024**. Packages are currently unpublished; use the local workspace or a path dependency. Rustify is in early development, and API stability is not yet promised. See [release readiness](docs/release/README.md) for validation evidence and outstanding publication gates.

## Quick start

### Try the example

```sh
git clone https://github.com/lemadane/rustify.git
cd rustify
cargo run -p rustify-web --example hello
```

In another terminal:

```sh
curl http://127.0.0.1:3000/
# {"message":"Hello World"}

curl http://127.0.0.1:3000/hello/Lem
# Hello, Lem!
```

The example listens on loopback port 3000 and drains connections on Ctrl-C or Unix SIGTERM.

### Create an application

Create a Rust binary with `cargo new my-app`. In its `Cargo.toml`, use Edition 2024 and add these dependencies, adjusting the path to your Rustify checkout:

```toml
[dependencies]
rustify = { package = "rustify-web", path = "../rustify/crates/rustify-web" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Replace `src/main.rs` with:

```rust
use rustify::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let mut app = Rustify::new();

    app.get("/", async |_, reply| {
        reply.json(json!({ "message": "Hello from Rustify!" }))
    })?;

    app.get("/hello/{name}", async |request, reply| {
        reply.text(format!("Hello, {}!", request.param("name")?))
    })?;

    app.listen("127.0.0.1:3000").await
}
```

Run `cargo run` from your application directory. The public dependency is named `rustify-web`; the alias above lets application code import it as `rustify`.

## Features

The default build includes the HTTP foundation. Optional integrations are enabled explicitly.

| Area | Supported capabilities |
| --- | --- |
| Routing and handlers | Async functions; GET, POST, PUT, PATCH, DELETE, HEAD, and OPTIONS; path parameters and repeated query parameters |
| Requests and responses | Typed JSON deserialization; JSON, text, HTML, and bytes; headers and status codes |
| Plugins and lifecycle | Transactional registration, nested prefixes, scoped services, dependency checks, and request/startup/shutdown hooks |
| Schema contracts | Compiled JSON Schema for bodies, parameters, queries, headers, and status-specific responses |
| Testing | In-process request injection using the same dispatcher as the HTTP server |
| Streaming | Demand-driven request/response streams and server-sent events |
| Operations | Body/header limits, deadlines, connection limits, graceful shutdown, stable diagnostics, and structured Tracing events |
| Introspection | Registration-derived manifests, route metadata, source locations, and schema inspection |

### Optional feature flags

Enable these on your `rustify-web` dependency, for example `features = ["security", "sql"]`.

| Feature | Adds |
| --- | --- |
| `session-auth` | Cookie-session login/logout, CSRF, current-user lookup, and PrimalJS-compatible endpoints |
| `security` | CORS, bearer authentication/authorization, signed cookies, sessions, and rate limiting |
| `http2`, `tls`, `websocket`, `multipart` | Individual transport capabilities; `transport` enables all four |
| `sql` | SQL-first SQLite access, bound query templates, row mapping, transactions, and migrations |
| `sql-postgres`, `sql-mysql` | Additional PostgreSQL or MySQL/MariaDB drivers for the SQL API |
| `sql-checked` | SQLx compile-time query checking; see [requirements and syntax](docs/sql.md) |
| `sqlite` | SQLite pool and migration lifecycle integration through `rustify-ecosystem` |
| `jobs`, `cache`, `templates` | Bounded background jobs, expiring memory cache, or MiniJinja templates |
| `s3` | S3-compatible object reads/writes, lazy file handles, listing, and presigned URLs |
| `ecosystem` | Convenience bundle: `sqlite`, `jobs`, `cache`, and `templates` |
| `openapi`, `static-files` | OpenAPI export or contained static-file serving; `tooling` enables both |
| `mcp` | Explicitly registered, authorized local stdio MCP tools |

`sql` and `sqlite` are separate integrations: use `sql` for the SQL-first query API, or `sqlite` for the ecosystem's SQLite service. Neither is enabled in the default HTTP build.

## Handlers, plugins, and schemas

### Named handlers

Handlers can be ordinary async functions. No framework routing macro is required.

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

### Scoped plugins and hooks

Inside application setup, group related routes under a prefix and attach hooks to that scope:

```rust
app.register_with(PluginOptions::new("users").prefix("/api"), |plugin| {
    plugin.add_hook(Hook::PreHandler, async |request| {
        // Add request checks here; hooks may continue or return a response.
        Ok(request.into())
    });
    plugin.get("/users", async |_, reply| reply.json(json!([])))?;
    Ok(())
})?;
```

This registers `GET /api/users`. Child services and hooks do not leak into parent or sibling scopes. See [plugins and lifecycle](docs/plugins.md) for dependencies, hook order, scoped errors, and cleanup behavior.

### Request and response contracts

Declare schemas with `schemars = "1"` and `#[derive(JsonSchema)]`, or provide raw JSON Schema. Contracts compile during registration and are enforced on incoming data and outgoing responses. Handlers remain responsible for business validation.

The [users example](crates/rustify-web/examples/users.rs) demonstrates schema-backed endpoints. Read [schema validation and response contracts](docs/schemas.md) for typed declarations and status-specific responses.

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

HTTP errors are returned as responses; malformed injection configuration returns `Err`. Injection shares dispatch logic with the server but bypasses wire parsing, connections, and application startup/shutdown hooks. Use real-socket tests for transport behavior.

## SQL and application services

**Rustify SQL** provides SQLite, PostgreSQL, and MySQL/MariaDB pools through SQLx, with bound SQL templates, row/insert/update derives, batched inserts, transactions, savepoints, and forward migrations with checksum validation.

Run the SQLite-backed HTTP example:

```sh
cargo run -p rustify-web --example sql --features sql
# In another terminal:
curl http://127.0.0.1:3000/notes
```

The example uses an in-memory database. For persistent databases, migration setup, query syntax, and backend-specific type limits, see [the SQL guide](docs/sql.md).

The [ecosystem guide](docs/ecosystem.md) covers SQLite lifecycle integration, background jobs, caching, and templates. Jobs and caches are process-local; they do not provide durable queues or distributed storage.

## CLI tooling

Install from the repository root:

```sh
cargo install --path crates/rustify-cli --locked
rustify --help
```

### Format Rust code

```sh
rustup component add rustfmt
rustify fmt                         # Format the current Cargo workspace
rustify fmt --check                 # Check formatting without writing files
rustify fmt src/main.rs             # Format an explicit Rust file
rustify fmt --stdin < src/main.rs   # Write formatted source to stdout
```

The formatter uses the installed `cargo fmt`/`rustfmt` and respects project configuration. No editor extension is required. See [formatting options](docs/tooling.md#rust-code-formatting).

### Inspect application metadata

Export the example's actual registrations, then inspect them offline:

```sh
mkdir -p .rustify
cargo run -p rustify-web --example users -- .rustify/architecture.json
rustify inspect --manifest .rustify/architecture.json --json
rustify routes --manifest .rustify/architecture.json --json
rustify schema --manifest .rustify/architecture.json --json
rustify validate --manifest .rustify/architecture.json --json
rustify openapi --manifest .rustify/architecture.json
```

The manifest comes from explicit registrations, not source scanning. Inspection does not infer authentication or expose business functions as MCP tools. The `users` example generates responses with a shared counter; it does not persist users.

### Scaffold and database tools

```sh
rustify scaffold ../my-rustify-app --name my-app --rustify-path "$PWD/crates/rustify-web"
```

Scaffolding creates a new project and refuses to overwrite an existing directory. For optional SQL commands, install the CLI with `--features sql`. Database commands read the connection URL from `RUSTIFY_DATABASE_URL`; available commands include `validate`, `schema`, `explain`, `generate`, `lint`, and `migrate`. See [CLI and tooling](docs/tooling.md) and [SQL tooling](docs/sql.md).

## Examples

Run examples from the repository root with `cargo run -p rustify-web --example <name>`, adding the features listed below.

| Example | What it demonstrates | Additional arguments |
| --- | --- | --- |
| [hello](crates/rustify-web/examples/hello.rs) | JSON responses and path parameters | — |
| [users](crates/rustify-web/examples/users.rs) | Schema contracts and manifest export | — |
| [plugins](crates/rustify-web/examples/plugins.rs) | Scoped hooks, services, and public/protected routes | — |
| [session_auth](crates/rustify-web/examples/session_auth.rs) | PrimalJS-compatible session auth with an Argon2 verifier | `--features session-auth` |
| [security](crates/rustify-web/examples/security.rs) | Optional security plugins | `--features security` |
| [transport](crates/rustify-web/examples/transport.rs) | Streaming, SSE, and optional transports | `--features transport` |
| [sql](crates/rustify-web/examples/sql.rs) | Bound SQL and a database-backed route | `--features sql` |
| [sqlite_app](crates/rustify-web/examples/sqlite_app.rs) | SQLite, migrations, jobs, caching, and templates | `--features ecosystem` |
| [s3](crates/rustify-web/examples/s3.rs) | Optional S3 bucket client and scoped object reads | `--features s3` |
| [ssr](crates/rustify-web/examples/ssr.rs) | Server-rendered HTML, static assets, and OpenAPI | `--features tooling,templates` |
| [mcp](crates/rustify-web/examples/mcp.rs) | Explicit local stdio MCP tools | `--features mcp` |
| [deployment](crates/rustify-web/examples/deployment.rs) | Readiness, liveness, and graceful shutdown | — |

Consult each example's source and its guide for environment variables and optional runtime configuration. Run HTTP examples one at a time when they share port 3000.

## Workspace

| Crate | Responsibility |
| --- | --- |
| [`rustify-web`](crates/rustify-web) | Public API, prelude, feature flags, and examples |
| [`rustify-core`](crates/rustify-core) | Routing, dispatch, schemas, server, injection, and metadata |
| [`rustify-security`](crates/rustify-security) | Scoped security plugins and storage interfaces |
| [`rustify-ecosystem`](crates/rustify-ecosystem) | SQLite services, jobs, cache, templates, and optional S3 storage |
| [`rustify-sql`](crates/rustify-sql) | SQL pools, queries, transactions, mapping, and migrations |
| [`rustify-sql-macros`](crates/rustify-sql-macros) | SQL templates, SQL files, and mapping/write derives |
| [`rustify-tooling`](crates/rustify-tooling) | OpenAPI, static files, and explicit MCP tools |
| [`rustify-cli`](crates/rustify-cli) | Formatting, inspection, scaffolding, and optional SQL commands |

## Documentation

| Topic | Guides |
| --- | --- |
| Build an API | [HTTP API](docs/api.md) · [Schemas](docs/schemas.md) · [Plugins and hooks](docs/plugins.md) |
| Add services | [SQL and migrations](docs/sql.md) · [Jobs, cache, SQLite, and templates](docs/ecosystem.md) · [S3 storage](docs/s3.md) |
| Secure and stream | [Security](docs/security.md) · [Session auth and PrimalJS](docs/session-auth.md) · [Transport, TLS, WebSockets, and uploads](docs/transport.md) |
| Developer tooling | [CLI, OpenAPI, static files, SSR, and MCP](docs/tooling.md) |
| Operate an application | [Resource limits and logging](docs/operations.md) · [Deployment](docs/maintenance/deployment.md) |
| Maintain and upgrade | [Compatibility](docs/maintenance/README.md) · [Upgrade guidance](docs/maintenance/upgrading.md) · [Changelog](CHANGELOG.md) |
| Understand the project | [Architecture](docs/architecture.md) · [Implementation roadmap](docs/roadmap.md) · [Extension roadmap](docs/unified-framework-roadmap.md) · [Fastify reference](docs/fastify-reference.md) |

## Project status

Rustify is an early framework, not an audited production release. Package names remain provisional. Implemented features and future work are tracked separately in the roadmap; pre-serialization payload hooks remain future work.

[Release readiness](docs/release/README.md) records local tests, security review notes, benchmarks, and remaining gates. Those measurements are workload-specific and are not comparative performance claims. Review each integration's documented limits before relying on it in an application.

## Contributing and validation

Contributions should preserve explicit registration, plugin scope isolation, and shared dispatch behavior between the server and injection tests. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and [the architecture guide](docs/architecture.md). See [SECURITY.md](SECURITY.md) for security reporting guidance.

Run from the workspace root:

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo doc --workspace --all-features --no-deps --locked
```

## License

MIT licensed. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES).

Rustify is independent of the Fastify project.
