# Rustify roadmap — Phases 1–9

Phases 1–6 and the selected Phase 8 integrations are implemented within the boundaries below. Phase 7 release checks and evidence are implemented, with publication gates still open. Phase 8 extends the original roadmap with a concrete first integration set; Phase 9 maintenance foundations are implemented; sustained support commitments await releases and named maintainers. This document defines deliverables and completion criteria without promising release dates.

Rustify remains an early framework: it has not been audited for production, published to crates.io, or comparatively benchmarked. An implemented phase does not imply full Fastify feature parity.

| Phase | Focus | Status |
| --- | --- | --- |
| 1 | HTTP foundation | Implemented |
| 2 | Plugins and lifecycle | Implemented; hook boundaries documented |
| 3 | Schema contracts and testing | Implemented |
| 4 | Security plugins | Implemented; optional feature |
| 5 | Transport and streaming | Implemented; protocol limits documented |
| 6 | Tooling and integrations | Implemented; export and MCP boundaries documented |
| 7 | Release readiness | Checks and baseline evidence implemented; publication gates open |
| 8 | Application ecosystem | Implemented for the selected optional integrations |
| 9 | Production maturity and maintenance | Maintenance/deployment foundations implemented; ongoing support gates open |

## Phase 1 — HTTP foundation

**Purpose:** Run and test native Rust HTTP applications directly on Tokio and Hyper.

Implemented deliverables:

- HTTP/1.1 serving and async function handlers with GET, POST, PUT, PATCH, DELETE, HEAD, and OPTIONS route registration.
- Path parameters, repeated query parameters, headers, bounded bodies, and typed JSON deserialization.
- JSON, text, HTML, and byte responses with configurable status codes and headers.
- Central error rendering and structured diagnostics with stable codes.
- Body, header, request, and connection limits; bounded graceful shutdown; structured Tracing events.
- Unit and integration tests, runnable examples, request injection, and registration-derived manifests with offline CLI inspection.

**Verification:** Automated coverage includes routing, response framing, errors, limits, and shutdown, including real-socket tests. Injection shares dispatch logic with HTTP serving but bypasses wire parsing and connection management.

See [API and HTTP semantics](api.md), [operations](operations.md), and the [README examples](../README.md#run-an-example).

## Phase 2 — Plugins and lifecycle

**Purpose:** Compose applications with isolated plugins, inherited services, and predictable hooks.

Implemented deliverables:

- Transactional plugin registration, nested scopes, and route prefixes; failed registration rolls back the registered subtree.
- Typed services with parent-to-child inheritance and local shadowing, explicit service requirements, and plugin dependencies.
- Scoped request, send, error, and timeout hooks with scoped error renderers.
- Application readiness, listening, and close hooks for async initialization and cleanup.
- Scoped manifests and CLI inspection of registered plugins and dependencies.

**Verification:** Tests cover scope isolation, inheritance, hook order, registration rollback, dependencies, startup failures, and shutdown behavior.

**Boundaries:** Registration itself is synchronous. Pre-serialization payload interception remains future work. Phase 5 adds local body-completion/abort observers; these do not prove remote delivery. Rollback cannot reverse external side effects. Inspection reports declared service types and plugin dependencies; it does not infer arbitrary dependencies or external service readiness.

See [plugins, scoped services, and lifecycle hooks](plugins.md) for supported stages and exact ordering.

## Phase 3 — Schema contracts and testing

**Purpose:** Enforce declared request and response contracts across injection and HTTP serving.

Implemented deliverables:

- Offline JSON Schema compilation at registration for bodies, path parameters, query parameters, and headers.
- Generated schemas from Rust types and explicit JSON Schema declarations, including local references.
- Request validation before handlers and status-specific response contracts.
- Schema-checked Serde JSON serialization and final response validation after send hooks.
- Injection response decoding helpers and expanded injection/socket parity tests.
- Manifest version 3 describing enforced contracts, with offline CLI schema compilation and inspection.

**Verification:** Tests cover invalid contracts, malformed input, media types, validation order, exact response statuses, post-hook output, local references, error redaction, and real HTTP behavior.

**Boundaries:** Schema retrieval cannot access files or the network. Validation does not coerce values, insert defaults, or strip fields. Serialization uses Serde; generated fast serializers and performance improvements are not claimed. Business validation remains the application's responsibility.

See [schema validation and response contracts](schemas.md).

## Phase 4 — Security plugins

**Purpose:** Provide reusable security features through the scoped plugin system.

Implemented deliverables:

- CORS configuration and preflight handling with explicit origin and credential policies.
- Authentication integration and authorization hooks with consistent rejection behavior.
- Cookie parsing and response helpers, including signing and security attributes where applicable.
- Session lifecycle and storage interfaces, with documented expiration and invalidation behavior.
- Configurable rate limiting with explicit key selection, limits, and storage behavior.

**Verification:** Each plugin has documented defaults, scope behavior, examples, and tests for accepted and rejected requests. Tests cover preflight handling, cookie tampering, session expiration/invalidation, and rate-limit boundaries. Proxy trust and client identity assumptions are explicit.

**Dependencies:** Phase 2 scopes/hooks and Phase 3 contracts. Authentication uses an application-supplied bearer-token verifier; no identity provider or JWT/OAuth implementation is bundled. Session and rate-limit stores are bounded and process-local, with interfaces for external stores. See [the security guide](security.md) for defaults, registration order, storage semantics, and limitations.

## Phase 5 — Transport and streaming

**Purpose:** Support secure connections, long-lived responses, and incremental body processing.

Implemented deliverables:

- Rustls TLS and HTTP/2 serving with documented configuration and protocol negotiation.
- Streaming request/response support with backpressure and bounded buffering.
- Server-sent events and WebSockets with connection lifecycle handling.
- Multipart uploads with configurable size limits and cleanup behavior.
- Transport lifecycle tracking to support completion and abort observers.

**Verification:** Real-socket tests cover protocols, disconnects, cancellation, slow consumers, upload limits, and graceful shutdown of long-lived connections. Streaming APIs document how timeouts, hooks, and response contracts apply once headers or body data have been sent.

**Dependencies:** Phase 1 server and dispatch extensions, plus Phase 2 lifecycle integration. Streaming is explicit and preserves buffered APIs. TLS, HTTP/2, WebSockets, and multipart parsing are opt-in. See [transport.md](transport.md) for exact protocol, deadline, observer, and upload cleanup semantics.

## Phase 6 — Tooling and integrations

**Purpose:** Turn registered metadata into useful documentation, development tools, and web integrations.

Implemented deliverables:

- OpenAPI 3.1.1 generation from enforced route contracts, relocated local schema references, strict unsupported-mapping errors, and explicit partial export diagnostics.
- Optional capability-contained static file serving with MIME types, bounded reads, ETags/Last-Modified, conditional requests, and traversal/symlink tests.
- CLI `openapi`, `diagnose`, and `scaffold` commands backed by actual manifest/framework behavior; scaffolded projects use local unpublished crate paths and never overwrite existing directories.
- Native SSR example combining MiniJinja, HTML replies, scoped assets, and an explicitly selected API document.
- Optional MCP stdio integration through the official Rust SDK, with explicit tool registration, offline input validation, application-selected principals, per-list/call authorization, and execution limits.

**Verification:** Generated documents validate against the official OpenAPI schema; tests check reference semantics and mapping errors. Scaffolded projects compile/test and serve a health endpoint. Static tests cover containment, special files, validators, limits, and real HTTP. MCP tests exercise JSON-RPC initialization, authorization, validation, cancellation, and errors. SSR and stdio examples have runtime smoke checks. Feature isolation and Rust 1.94 compatibility are checked.

**Boundaries:** OpenAPI exports declared contracts without inferring security or arbitrary response types. Static serving is buffered and bounded, with no range slicing/index/SPA fallback. Scaffolding requires an explicit local Rustify path while crates remain unpublished. MCP is local stdio (SDK 3.12.1 / explicitly restricted protocol 2025-03-26), not HTTP/OAuth or automatic REST exposure. See [tooling.md](tooling.md).

**Dependencies:** Phase 3 contracts/manifests, Phase 2 scopes, and the Phase 8 MiniJinja adapter for the SSR example. Phase 7 release review remains pending.

## Phase 7 — Release readiness

**Purpose:** Establish evidence for security, performance, and a maintainable public release.

Implemented release-readiness work:

- Internal security review with tracked findings, dependency advisory checks, and license inventory.
- AddressSanitizer/libFuzzer harnesses for registration/manifest/request boundaries and real HTTP/1 input.
- Reproducible HTTP JSON and PostgreSQL transactional CRUD workloads with measured latency, throughput, server CPU and peak RSS.
- Package README/license/notice metadata, workspace package verification, archive checks, compatibility policy, security policy, and expanded CI.
- Timestamped crate-name checks. The CLI name is occupied; package ownership, canonical repository and private reporting setup remain release gates.
- CPU profiling was attempted but host permissions deny perf events. Profile-led optimization remains deferred; no comparative performance claim is made.

See [release readiness and evidence](release/README.md), [security findings](release/security-review.md), and [benchmark methodology](release/benchmarks.md). **This is not a published or production-audited release.**

**Completion criteria:** Release checks pass; security findings have documented dispositions; benchmark methodology and results are reproducible; public APIs and known limitations are documented. Publication is an explicit release action, not a consequence of editing this roadmap.

Benchmarks must publish hardware, toolchain versions, configurations, concurrent load, throughput, latency percentiles, memory/CPU, JSON workloads, and equivalent PostgreSQL CRUD scenarios. Compare competitors only after measurement; do not invent numbers or extrapolate from empty handlers.

**Dependencies:** Review the capabilities included in the intended release from Phases 1–6. Security review and measurement should also happen during implementation.

## Phase 8 — Application ecosystem

**Status: Implemented for SQLite, Tokio jobs, a memory cache, and MiniJinja templates.**

**Purpose:** Make common application infrastructure easy to integrate through optional packages and examples.

Implemented deliverables:

- Optional `rustify-ecosystem` package with independently selectable `sqlite`, `jobs`, `cache`, and `templates` features, also exposed through `rustify-web`.
- SQLx SQLite connection-pool startup/close hooks, readiness gating, and transaction examples against real SQLite files.
- Native SQLx migrations before HTTP readiness, applied-file validation, failure cleanup, and a runnable migration-only workflow.
- Bounded Tokio background jobs with explicit admission, retries, terminal outcomes, attempt deadlines, and bounded drain/cancellation on shutdown.
- Bounded in-memory byte caching with absolute TTL, explicit invalidation, and tokens that reject fills invalidated during a backing-store read.
- Trusted MiniJinja HTML templates with escaping, strict missing values, output/fuel limits, and a complete persistent notes application.

**Verification:** Tests cover real SQLite migration idempotence/checksums/failure rollback, transaction behavior and persistence, scoped readiness over HTTP, dependent job/database shutdown, retries/panics/timeouts/admission/cancellation, cache expiry and invalidation races, and template escaping/limits. The workspace owns the optional package; compatibility and runnable commands are documented in [the ecosystem guide](ecosystem.md).

**Boundaries:** The original ecosystem adapter remains SQLite-specific. The additional [Rustify SQL API](sql.md) supplies optional SQLite/PostgreSQL/MySQL/MariaDB drivers; external queue/cache services are not bundled. Jobs and cache are process-local, with no durable or distributed guarantees. Migrations use SQLx tooling and history. The optional Rustify SQL CLI now includes a forward-migration command. Template rendering uses existing `Reply::html`; Phase 6 builds on it for the SSR example; Phase 7 release review remains pending. Database, job, and template dependencies remain optional for core/default HTTP applications.

**Dependencies:** Implemented Phase 2 plugin/lifecycle APIs. Dependent workers belong in child scopes so they close before parent database pools. Phase 7 checks are available; no publication or production readiness is implied by this early integration set.

## Phase 9 — Production maturity and maintenance

**Status: Maintenance and deployment foundations implemented.** This is an extension to the original roadmap.

**Purpose:** Sustain deployed applications through predictable upgrades, operational guidance, and ecosystem maintenance.

Implemented deliverables:

- Public API/plugin/manifest compatibility policy and a compiler/integration compatibility matrix.
- Concrete pre-release upgrade guidance for the Rust 1.94, SQLx, MCP, time, and TLS parser changes.
- Saved manifest versions 1–4 exercised through CLI validation/export, with unknown versions rejected.
- A persisted SQLx 0.8 migration-history fixture tested with SQLx 0.9, including checksum validation, existing rows, writes and restart.
- A runnable deployment example with readiness/liveness, bounded drain propagation, SIGTERM cleanup and query-redaction smoke coverage.
- Non-root container/Compose and host-side nginx recipes, with container/proxy checks configured in CI.
- Dependency update automation configuration, sanitized bug-report template, security-response procedure, support/EOL policy and operational runbooks.

See [maintenance and compatibility](maintenance/README.md), [upgrade steps](maintenance/upgrading.md), and [deployment guidance](maintenance/deployment.md).

**Verification:** Native deployment shutdown/readiness is exercised locally; container and nginx checks require Docker and are configured in CI. Source examples, migration fixtures and manifest compatibility tests run with the workspace suite. No local Docker installation was available for executing the image checks.

**Ongoing completion criteria:** Publish support commitments only when maintainers can sustain them. Maintain the compatibility matrix, exercise upgrade/deployment paths and track security/regression reports as releases evolve.

**Dependencies and open gates:** Published releases, operational feedback, a canonical repository/private reporting channel and identified maintainers. There are no supported published versions or LTS/production certification promises today. This ongoing maintenance program cannot be completed once and then abandoned.

## Delivery rules

- Keep the framework native Rust, function-first, and explicit; do not wrap another web framework or require a JavaScript runtime.
- Preserve scope isolation, transactional registration, offline schema compilation, and shared dispatch behavior between injection and serving.
- Add tests and documentation with each capability; record limitations alongside supported behavior.
- Update phase status only when deliverables are implemented and verified. Proposals and placeholder APIs are not completed features.
- Follow the checks in [CONTRIBUTING.md](../CONTRIBUTING.md) for implementation changes.

## Beyond the existing phases

The [unified framework extension roadmap](unified-framework-roadmap.md) maps the supplied SQL and broader application-toolkit proposals to current repository support and proposed milestones E1–E7. These milestones do not renumber Phases 1–9 or mark unimplemented integrations as available. The proposed first milestone is embedded application resources and a relocated single-executable example.
