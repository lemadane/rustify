# Working on Rustify

- Rustify is a native Rust Edition 2024 workspace, directly on Tokio and Hyper.
- Read README.md and docs/architecture.md before changing application semantics.
- Keep registration function-first and explicit. Do not wrap Axum, Actix, or a JavaScript runtime.
- Core modules live in crates/rustify-core; rustify-web exposes the public API; rustify-cli reads exported manifests.
- Keep HTTP serving and injection on the same dispatcher. Use ephemeral loopback sockets for transport tests.
- Never fabricate implemented features, benchmark data, authentication metadata, or security claims.
- Use stable diagnostic codes. Do not log request bodies, credentials, query strings, or raw path values.
- No unsafe Rust. No placeholder implementations. Preserve plugin scope isolation and transactional registration. Compile schemas before route insertion and validate final response output after hooks. Schema retrieval must stay offline. Transport observers report local consumption/cancellation only, never remote delivery. Preserve backpressure, scoped cleanup, and schema rejection for incompatible streaming contracts.
- After code changes run cargo fmt, cargo check --workspace --all-targets, cargo clippy --workspace --all-targets -- -D warnings, and cargo test --workspace.

- Optional security plugins live in crates/rustify-security and are re-exported by rustify-web with its security feature. Run checks with --all-features to include that integration and example. Preserve fail-closed storage behavior, bounded stores, session invalidation, and direct-peer identity; never trust forwarded headers implicitly.

- Optional application integrations live in crates/rustify-ecosystem. Check all features and independent feature builds. Preserve no-I/O registration, migration readiness gating, child-worker-before-parent-pool cleanup, bounded queues/caches/templates, and explicit process-local semantics. SQLite tests must use real backing databases. Do not claim durable jobs, distributed invalidation, or unsupported database adapters.

- Phase 6 integrations live in crates/rustify-tooling. Preserve strict OpenAPI mapping or explicitly marked omissions, offline schema behavior, capability-based static containment, bounded reads, and explicit MCP registration/authorization. Scaffolds must never overwrite existing paths. MCP is optional local stdio; do not infer HTTP authentication or auto-expose routes. Check standalone feature builds and scaffolded applications.
