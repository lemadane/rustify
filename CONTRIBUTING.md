# Contributing

Use Rust Edition 2024 and keep the framework native. Prefer functions, explicit types, clear names, and small modules. Avoid framework-specific procedural macros and unsafe Rust. Changes to HTTP behavior need both injection coverage and socket tests when transport is involved.

Run from the workspace root:

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo doc --workspace --all-features --no-deps --locked
```

The test suite includes diagnostics, routing precedence/conflicts, all supported methods, HEAD framing, query/path decoding, JSON errors, typed services, response framing, body/deadline limits, error sanitization, panics, CLI behavior, chunked HTTP bodies, header/body deadlines, and graceful shutdown. Phase 2 coverage includes nested service/hook isolation, late inheritance, registration rollback, dependencies, request-local values, short-circuiting, scoped errors, hook timeouts/panics, application boot/close ordering and failure cleanup, and manifest compatibility. Phase 3 covers compiled schemas, hook ordering, status-specific response contracts, post-hook validation, redaction, offline references, and network/injection parity. Phase 4 covers CORS/preflights, bearer verification, authorization, cookie tampering, session lifecycle and stale writes, storage failures/capacity, concurrent rate limits, and direct peer handling. Phase 5 covers streaming/backpressure, abort observers, upload limits, WebSocket handshake/limits/shutdown, HTTP/2 concurrency/cancellation, and TLS validation/ALPN. Phase 8 covers real temporary SQLite migrations/transactions/restarts, pool and worker lifecycle ordering, job admission/retry/cancellation, cache expiration/invalidation races, and bounded escaped template rendering. Phase 6 covers OpenAPI structure/reference relocation, CLI generation/diagnostics, static containment/validators/HTTP parity, and MCP JSON-RPC authorization/validation/cancellation. Socket tests bind ephemeral loopback ports. They do not require external services. Do not claim injection tests exercise the HTTP wire parser.

Keep manifests and documentation aligned with implemented behavior. Give externally visible errors stable codes. If an API change affects manifest consumers, consider versioning. Never report unimplemented transport hooks or MCP features as implemented. Keep dependency additions justified and avoid nonfunctional scaffolding.

The current implementation is checked with Rust 1.95.0 and the declared minimum, Rust 1.94.0 (Edition 2024); CI checks that toolchain separately. The lockfile is included for repeatable workspace validation.

## Release evidence

Before proposing a release, run [the release checks](docs/release/README.md).
Keep fuzz/benchmark lockfiles committed, preserve seed regressions and report real
workload configurations. CI fuzz runs are smoke campaigns, not exhaustive security
evidence. Never hide an advisory without a scoped, reviewed disposition. Updating
a roadmap or passing local package checks does not authorize publication.

Deployment and compatibility changes must preserve the saved manifest/SQLite upgrade fixtures and pass scripts/deployment-smoke.py. Container/proxy CI checks require Docker; do not report them as locally verified if Docker is unavailable.


SQL changes must preserve value/identifier separation, transaction cancellation
rollback and atomic bulk batches. Run the SQL/CLI tests with all features, the
checked-SQL smoke script, and the disposable PostgreSQL runner when available.
External backend tests are explicitly ignored without a disposable database;
MySQL/MariaDB service jobs are configured in CI. Check each SQL driver feature
independently. Portable dynamic templates are runtime-validated; never label
them compile-time schema-checked. See docs/sql.md for the API boundaries.
