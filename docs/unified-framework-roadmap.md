# Unified application framework roadmap

This proposal translates the three supplied SQL/framework notes into a staged
extension of Rustify. It does not mark new modules as implemented, change the
status of [Phases 1–9](roadmap.md), or promise release dates. The SQL implementation
already delivered is described in [sql.md](sql.md); its documented limits still
apply. The comparison below concerns this repository, not independent claims
about current Bun or Laravel capabilities.

The direction is a consistent native Rust API for common application needs:
Fastify-inspired function registration and scopes, integrated application
services, and productive tooling. Reuse proven libraries behind optional
adapters. Keep the default HTTP build small and preserve explicit registration,
typed service ownership, readiness, bounded shutdown and diagnostic codes.
Cargo and Tokio remain the build/test and async foundations.

## What exists and what is missing

| Capability from the proposals | Current repository support | Remaining work |
| --- | --- | --- |
| SQL-first database access | Optional SQLite, PostgreSQL and MySQL/MariaDB drivers; bindings, fragments, identifiers, lists, row/write derives, bulk batches, transactions/savepoints, files, migrations and CLI | Native JSON and additional database types; backend-specific APIs where needed |
| Compile-time SQL checking | SQLx checked macro alias using SQLx syntax, typed pools and schema/metadata | The proposed `sql_checked!(db, "... {name} ...")` portable syntax is not implemented |
| HTTP server | Native Tokio/Hyper HTTP/1, optional HTTP/2/TLS, scoped hooks and injection | Preserve these foundations rather than introduce a second server |
| Async concurrency | Async handlers and pooled SQL futures can be composed with Tokio | Convenience examples and consistent cancellation guidance; an outbound HTTP client is not bundled |
| Single native executable | Cargo builds the application executable; template sources can use `include_str!`; applications can use SQLx embedded migrations | Integrated embedded assets/resource manifest and a runnable relocated application example; native platform dependencies still matter |
| Frontend assets | Bounded filesystem static serving and MiniJinja SSR | Asset build pipeline, embedded serving, fingerprints and development workflow |
| WebSockets and topics | HTTP/1.1 WebSocket upgrade, frame/message limits, idle deadlines and shutdown tracking | Topic subscriptions, authorization integration, fan-out and slow-consumer policy; compression is not enabled |
| Redis/Valkey | Process-local bounded cache; session/rate-limit storage extension traits | Network client lifecycle and concrete external adapters |
| S3/MinIO/R2 | No object-storage adapter | Streaming object API, endpoint configuration, presigned operations and provider contract tests |
| Streaming HTML rewriting | HTML replies, bounded template rendering and generic response streams | Incremental HTML transformation preserving transport flow control |
| CPU worker pools | Bounded process-local async job queue with one worker | Explicit CPU/blocking executor, concurrency/admission limits and honest cancellation semantics |
| Testing utilities | Cargo tests, shared-dispatch HTTP injection, real socket tests, temporary database runners | Reusable database/fixture helpers and service fakes; no replacement Rust test runner |
| TCP/UDP/DNS | Tokio/std facilities available to application code; framework HTTP/TLS transport | Optional managed listener/resolver integrations only where lifecycle ownership adds value |
| Password hashing | Authentication hooks, signed cookies and sessions | Password hashing/verification and rehash policy through a maintained cryptography library |
| Files and processes | Rust/std/Tokio APIs; contained static-file adapter | Optional scoped filesystem/process services with bounded I/O and cleanup |
| Markdown | No renderer adapter | Optional rendering with an explicit raw-HTML policy |
| Secrets | Application-supplied configuration | Typed secret-provider interface, redaction, rotation and provider adapters |

The current SQL API uses SQLx Any's portable types. MySQL/MariaDB TINYINT/BOOLEAN
result columns require a signed cast; native JSON, arrays, UUIDs and date/time
are not automatically portable. Dropping a query future is not a promise that a
remote database statement has stopped. Neither SQL pooling nor local jobs imply
durable distributed execution.

## Proposed delivery order

These are extension milestones E1–E7, not replacements for the existing phases.
Names below describe intended responsibilities; they are not existing public
modules or finalized crate names. Each milestone can ship independently once its
own acceptance criteria pass.

### E1 — Embedded application resources

Add an optional asset registry for compile-time bytes and explicit route mounts.
Compose it with existing template sources and SQLx embedded migrations. Provide
one example that serves an API, renders HTML, loads assets and applies migrations
without reading its source checkout at runtime.

Scope:

- Explicit resource inclusion, MIME types and duplicate-path rejection.
- Stable content fingerprints, conditional GET/HEAD behavior and cache policy.
- Consistent path decoding and rejection rules between injection and real HTTP.
- Resource inventory available to tooling without exposing file contents/secrets.
- Runtime database location/configuration separate from immutable embedded data.

Accept when the built example works after copying only the executable into an
empty working directory, creating a fresh database there, then restarting it.
Verify asset bytes, traversal rejection, validators, HEAD framing, escaped SSR,
migration history and failures before readiness. Describe per-platform runtime
library requirements: one application binary does not automatically mean a fully
static or cross-platform executable. Do not embed deployment secrets.

This is the recommended first implementation milestone because it composes
existing HTTP, SQL, templates and deployment work without depending on new
external services.

### E2 — WebSocket topic messaging

Build an optional process-local topic service on the existing WebSocket layer.
Subscriptions and publishing require explicit application authorization. Define
whether publishers receive their own messages, ordering guarantees, and what
publish counts actually measure.

Bound topics, subscribers, message size and per-subscriber queues. Choose and
expose a slow-consumer policy; publishing must not block indefinitely on a slow
socket. Unsubscribe on disconnect and drain/cancel tracked tasks at shutdown.

Accept with real-socket tests for authorized and rejected subscriptions, scope
isolation, fan-out, ordering, disconnect cleanup, queue overflow and shutdown.
Publish results describe local acceptance, not remote delivery. Cross-process
fan-out and durable delivery remain separate capabilities.

### E3 — Redis/Valkey and object storage

Implement these as independent optional adapters, sharing lifecycle conventions
but not forcing either dependency into applications using the other.

Redis/Valkey scope: connection/TLS configuration, bounded operation deadlines,
explicit reconnect behavior, get/set/delete/expiry primitives and scoped cleanup.
Add cache/session/rate-limit adapters only with defined consistency and atomicity
contracts. Define command retry behavior so ambiguous writes are not silently
replayed. A Redis client does not by itself create a durable job system.

Object-storage scope: bucket/endpoint/region configuration; streaming get/put;
head/delete; presigned operations; bounded buffers and cancellation cleanup.
Specify multipart abort behavior before exposing multipart uploads. Treat AWS
S3, MinIO and R2 compatibility as individually verified behavior, not an automatic
consequence of a shared protocol label.

Accept with isolated real Redis and Valkey service tests, an isolated S3-compatible
service test, and opt-in provider tests. Cover expiry, concurrent updates,
unavailability, credential redaction, cancellation and large streaming objects.
Record which provider operations were actually tested; no production resources
are required or inferred from developer credentials.

### E4 — Frontend build integration and content processing

Integrate a maintained asset toolchain through an explicit build step. Do not
implement a JavaScript/TypeScript compiler inside Rustify. Initially consume
prebuilt assets through E1; subsequently add dependency tracking, fingerprinted
outputs and a resource manifest. Keep development tooling out of production
request handling.

HTMX and AlpineJS can be served as browser assets; they do not require server-side
execution. PrimalJS-specific integration requires identifying the intended
project/version and its build contract before designing an adapter.

Add streaming HTML rewriting as a separate feature, with bounded parser buffers,
chunk-boundary correctness and flow control. Add Markdown rendering separately,
with explicit treatment of raw HTML and sanitization. Rendering or rewriting is
not equivalent to sanitizing untrusted markup.

Accept with repeatable clean/incremental asset builds, missing-import diagnostics,
source-map policy and relocated executable tests. For HTML, cover split UTF-8 and
tag boundaries, invalid input, output limits, cancellation and HTTP framing.
Rewritten bodies must not retain stale Content-Length or validators.

### E5 — CPU workers and reusable application testing

Keep async I/O on Tokio. Provide bounded admission and configurable concurrency
for CPU/blocking tasks through an established executor. Define ownership and
shutdown before exposing a convenience API. Running blocking work cannot generally
be forcibly cancelled safely; hard termination requires process isolation.

Extract useful temporary database, migration and lifecycle fixtures from the
existing repository tests. Add application-owned service fakes via typed service
injection, without replacing Cargo tests or requiring a hidden global runtime.

Accept with queue saturation, task panic, cancellation-before-start, running-task
shutdown and worker-leak tests. Demonstrate that CPU work does not block ordinary
HTTP requests. Test fixtures must isolate databases and close resources even when
a test fails. The current async job queue retains its documented behavior.

### E6 — Passwords, secrets and managed system services

Add narrowly scoped features, rather than a general-purpose utility crate:

- Password hashing/verification through a maintained library, with encoded hash
  parameters, configurable cost, rehash checks and bounded CPU execution.
- Secret providers with redacted diagnostics and explicit refresh/rotation rules.
- Process execution using executable/argument arrays, deadlines, bounded captured
  output and child reaping. Shell interpretation must be an explicit opt-in.
- Filesystem operations with explicit roots/capabilities where containment is
  promised; ordinary path joining is insufficient.
- Managed TCP/UDP/DNS helpers only where they provide lifecycle or limit handling
  beyond existing Tokio/std APIs.

Select libraries and current security parameters during implementation using
primary documentation and advisories. No custom cryptographic algorithm is
planned. Accept with wrong-password/rehash tests, redaction checks, root-escape
rejection, child cleanup and bounded network/process I/O. Preserve distinctions
between cooperative task cancellation and process termination.

### E7 — Unified developer workflow and SQL depth

Make delivered capabilities discoverable through the facade, scaffolding,
capability manifests and diagnostics. Keep optional features independent and
allow applications to use underlying libraries for backend-specific operations.
Use a versioned manifest extension when changing the inspection contract; reject
unsupported versions rather than infer capabilities from source code.

Extend SQL based on concrete application needs: native JSON and richer type
mapping, streaming rows, and backend-specific COPY or notifications. Each backend
needs its own type/cancellation contract and live tests. Distributed transactions
are a separate design requiring recovery semantics, not a transaction helper
rename.

If adopting the proposed portable-looking checked macro syntax, specify backend
selection, offline schema metadata, invalidation and supported static query
shapes first. Dynamic fragments cannot acquire schema guarantees merely by being
passed to a macro. Preserve the existing SQLx checked API during any transition.

Accept with compile-pass/compile-fail consumer tests, backend contract tests,
standalone feature builds, scaffolded applications and versioned CLI fixtures.
No CLI command should claim a deployment is secure or a schema-compatible query
is safe to execute based only on static metadata.

## Cross-cutting completion criteria

A delivered adapter needs a documented public API, runnable example, stable error
codes, resource limits, lifecycle ownership and meaningful tests. Registration
must remain free of I/O and worker startup; explicit connection constructors can
perform I/O outside registration, as the SQL API documents.

Run applicable formatting, workspace/feature checks, Clippy, tests, MSRV checks
and dependency audits. Include real service tests for claimed database/provider
behavior. Update release evidence when code or dependency changes invalidate it;
existing [verification](release/verification.json) describes its recorded source,
not future roadmap work. Keep the [release gates](release/README.md) and ongoing
maintenance commitments visible.

Publication, hosted deployments and externally billed resources are separate
operations. This roadmap does not create them. There is no new implementation
status or parity claim for the proposed milestones until their code and
acceptance evidence exist.
