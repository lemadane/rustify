# Internal release security review

Scope: first-party sources for Phases 1–6 and selected Phase 8 integrations,
workspace dependency lockfile, distribution notices, and documented trust
boundaries. This is a bounded internal source/test review, not penetration
testing, certification, or an independent audit. Findings remain subject to
release-owner review.

## Reviewed boundaries

| Boundary | Evidence examined | Disposition |
| --- | --- | --- |
| HTTP framing and resource bounds | core config, request decoding, server/lifecycle, server/transport tests | Hyper owns wire parsing. Positive bounded configuration, header/body limits and HEAD/bodyless response normalization tested. |
| Registration, scope and schemas | route/application/schema; plugin/schema tests | Registration rollback, parent state isolation and offline schema retrieval retained. Definitions and manifests are trusted deployment input; offline does not mean CPU/memory bounded. |
| Authentication and browser state | security bearer/CORS/cookie/session/limiter; security tests | Exact CORS origins, duplicate credential rejection, signed cookies, session rotation and stale-writer rejection, fail-closed capacity, direct-peer identity retained. CORS is not authorization or CSRF protection. |
| Transport lifecycle | core server/body/WebSocket/multipart; transport tests | Cooperative cancellation and child cleanup tested. Callback CPU work can defeat cooperative deadlines; deployments need external resource isolation. |
| Filesystem/template boundary | tooling static files and ecosystem templates; static/template tests | Capability-relative opens and escape tests retained. Trusted static roots/templates are prerequisites; in-root links are intentionally readable. |
| Agent tools | tooling MCP implementation and duplex protocol tests | Explicit tool registration and authorization on list/call retained. Local stdio only; SDK frame parsing occurs before adapter JSON limits. |
| Database/jobs/cache | ecosystem implementations and real SQLite tests | Migration readiness, database cleanup order, bounded non-durable jobs and local cache invalidation retained. |
| Distribution | package archive verification and notice checks | Each archive carries MIT license/readme/notices; vendored OpenAPI schema retains Apache license. Names/ownership remain provisional. |

## Findings and decisions

| ID | Severity / scope | Finding and disposition |
| --- | --- | --- |
| REL-001 | Release blocker | rustify-cli exists in crates.io. Ownership is unverified. Resolve ownership or choose a new package name before publishing. Do not upload under assumptions. |
| REL-002 | Release blocker | No canonical repository URL, release owner or private security reporting destination is configured. SECURITY.md explicitly records this gap. |
| SEC-001 | Deployment constraint | Synchronous handlers, schema work and template processing are not preempted by Tokio timeouts. Keep definitions trusted, bound input and isolate hostile tenant workloads at process/deployment level. Not advertised as hard CPU isolation. |
| SEC-002 | Deployment constraint | MCP SDK parses local stdio frames before adapter size checks; verbose upstream tracing can expose payloads. Restrict stdio to trusted local callers, disable verbose rmcp tracing for secrets; no internet-facing MCP service is provided. |
| SEC-003 | Application responsibility | Session stores are process-local unless replaced; invalidation cannot revoke already executing application authorization; cookie-authenticated mutation needs app-specific CSRF protection and key rotation. Existing guides expose these limitations. |
| REL-003 | Measurement limitation | Host denies perf events. Profile-led optimization is deferred; baseline measurements must not be presented as proof of superiority or tuned capacity. |

Dependency advisories and fuzz outcomes are recorded separately in the evidence
files alongside this review. A clean advisory scan only means no known matching
advisory in that database snapshot. A short fuzz campaign does not establish
absence of bugs. Any crash/timeout/OOM artifact must be minimized, fixed and
retained as a regression before release.

[dependency-licenses.json](dependency-licenses.json) inventories declared license
expressions for the resolved all-feature workspace metadata, including development
and platform dependencies. It is evidence for review, not a legal conclusion or
an assertion that every platform dependency is linked into every binary.

## Dependency remediation

The initial scan found five advisories and three unmaintained-package warnings.
[audit-before-upgrades.json](audit-before-upgrades.json) retains that raw report.
[audit-workspace.json](audit-workspace.json) records the post-upgrade scan with
**zero vulnerabilities and zero warnings**, with no ignored advisory IDs.

- RUSTSEC-2026-0459: upgraded SQLx 0.8.6 to 0.9.1 and constrained SQLite bindings
  to 0.39.x (locked 0.39.1). This removes the affected bundled SQLite. The
  [RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2026-0459.html)
  describes exposure from crafted database/WAL files; application storage still
  must be trusted.
- RUSTSEC-2026-0009: constrained time to at least 0.3.47 (locked 0.3.55), fixing
  the [RFC 2822 parsing recursion issue](https://rustsec.org/advisories/RUSTSEC-2026-0009.html).
- RUSTSEC-2026-0189 and RUSTSEC-2026-0462: upgraded rmcp to 3.12.1 and adapted
  model/handler APIs. These advisories affected HTTP paths not enabled by the
  stdio adapter, but no exception is now required.
- RUSTSEC-2023-0071: the SQLx upgrade removed the old dormant RSA dependency path
  from the resolved workspace. Before upgrade, all-target/all-feature cargo tree
  confirmed no active RSA build path; no ignore was added.
- Removed unmaintained rustls-pemfile in favor of Rustls pki-types PEM parsing.
  SDK/dependency upgrades also removed the chrono/paste warning paths.

SQLx 0.9.1 requires Rust 1.94. The declared workspace/scaffold/CI minimum was
raised accordingly; this deliberate pre-release compatibility change is covered
in [the upgrade guide](../maintenance/upgrading.md). SQLx history persistence,
TLS handshakes and MCP authorization/negotiation remain regression requirements.

## Fuzz execution boundary

Local AddressSanitizer binaries failed during ASan initialization before target
execution. A debugger backtrace identified __interceptor_confstr and the host's
preloaded liboneagentproc.so monitoring library. The monitoring setup was left
unchanged. Local campaigns were run with cargo-fuzz --sanitizer none; ASan runs
remain configured for CI on a compatible host. Do not describe the local results
as successful ASan testing. The target scopes and remaining gaps are in
[the fuzz guide](../../fuzz/README.md).


## SQL extension and fuzz regression

The follow-up boundary campaign found Matchit 0.9.2 panicking on its 26th ordinary
named parameter. Registration now rejects more than 25 before insertion and also
rejects control characters. Escaped literal braces remain supported. The named
corpus regression and route test cover rejection without route mutation; refreshed
unsanitized campaigns completed (204,923 boundary / 24,382 HTTP/1 executions).

The optional SQL crate keeps template text separate from bound values, quotes
explicit identifiers per backend, renumbers composed fragments and rejects empty
lists and unqualified helper updates. Bulk batches use one transaction; failed
and cancelled transactions, savepoint rollback, file-backed persistence and
migration checksums have regression coverage. The live PostgreSQL contract passed
against a private disposable cluster, including idempotent migrations. SQLite and standalone CLI tests passed. The MySQL driver contract also passed on a private socket-only MariaDB 10.11.14 instance, including idempotent migrations. MySQL 8.4 and MariaDB 11.4 service tests are configured in CI; MySQL 8.4 was not run locally. Do not infer remote CI success from its configuration. MariaDB testing exposed SQLx Any's unsupported TINYINT result metadata: Rust bool parameters now use signed 0/1, and BOOLEAN/TINYINT columns require an explicit signed cast in SELECT.

The checked-SQL smoke test proved a valid SQLite column compiles and an absent
column fails compilation. This uses genuine SQLx macros with a direct SQLx
consumer dependency and typed-pool syntax, not schema checking of runtime-portable
templates. Portable type and tooling boundaries are in [SQL documentation](../sql.md).
Raw SQLx access and trusted SQL literals remain application capabilities, not a
sandbox. CLI inspection should use least-privilege credentials; migrate is an
explicit database write. CLI errors withhold database URLs and raw server details.
