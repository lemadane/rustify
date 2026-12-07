# Production maturity and maintenance

Phase 9 establishes development-time maintenance and deployment practices. It
does not create a published release, assign nonexistent maintainers, or promise
LTS, response times, uptime, or production certification. Publication, operational
feedback and named maintainers remain prerequisites for a sustained support program.

## Compatibility matrix

| Surface | Current development target | Evidence |
| --- | --- | --- |
| Compiler | Rust 1.94+, Edition 2024 | Separate MSRV and stable CI jobs |
| Public crates | Six workspace crates, prospective 0.1.0 | Workspace tests and package verification |
| Features | Default, individual transport/ecosystem/tooling features, all features | Feature-matrix CI |
| Manifest | Read versions 1–4; export 4; reject unknown versions | Saved version fixtures exercised through the CLI |
| OpenAPI | 3.1.1 export from manifest 3/4 | Official schema and mapping tests |
| MCP | SDK 3.12.1 locked; adapter advertises 2025-03-26 | Real JSON-RPC negotiation/policy/cancellation tests; local stdio only |
| SQLite | SQLx 0.9.1, libsqlite3-sys 0.39.x | Real migrations, transaction/cleanup tests and SQLx 0.8 history fixture |
| PostgreSQL | Application benchmark uses tokio-postgres | Local CRUD measurements; no built-in adapter/support commitment |
| Deployment | Linux SIGTERM, loopback HTTP, optional Docker/nginx recipes | Native deployment smoke; container/proxy checks configured in CI |

The matrix describes tested development targets, not a support contract for all
versions permitted by dependency semver ranges. See [upgrade steps](upgrading.md),
[deployment guidance](deployment.md), and [release gates](../release/README.md).

## Support and end of support

There are no published supported Rustify versions today. The current workspace
receives development fixes; historical snapshots are unsupported. Before a first
release, name owners and publish a supported-version table with release dates,
security-fix scope, channels and end-of-support dates. Promise only periods the
maintainers can sustain. Do not retroactively describe pre-release snapshots as LTS.

After release, announce breaking API/MSRV/plugin changes in release notes and an
upgrade guide. Keep crate versions aligned initially. Follow the 0.x compatibility
policy in the release guide; do not silently change diagnostic codes or manifest
semantics in a patch. Update this matrix and test archived compatibility fixtures
before dropping support for any previously supported manifest format.

## Maintenance workflow

Dependabot configuration proposes weekly workspace dependency updates, monthly
developer-tool updates, and monthly action updates once the repository is hosted.
It is configuration, not an already active external service. Weekly scheduled CI
also checks newly published advisories. No update auto-merges.

For each update: read primary release/advisory notes, review active feature paths,
update lockfiles, run stable/MSRV/feature/scaffold/package checks, and exercise
affected runtime behavior. A security upgrade can require a deliberate MSRV/API
migration, as the Phase 7 SQLite/MCP changes did. Do not hide a failing audit to
keep a green build. Preserve any reviewed exception's reason, exact scope,
owner, expiry and a test proving the affected feature remains unreachable.

Use the bug-report template for sanitized reproductions. Track the affected
revision/features, severity, regression range and resolution. Confirm a fix with
a regression at the real boundary (wire protocol, persisted database, or exported
manifest); retain minimized fuzz inputs. Reopen if the regression reappears.

Follow SECURITY.md for confidential findings. Until a private channel and owners
exist, public release is blocked. Once established: privately triage exposure,
prepare a fix and regression, rerun audits, coordinate upstream/downstream notice,
publish a versioned advisory and fixed-version guidance, then review the incident.
No response-time commitment is implied by this procedure.

The optional [SQL-first API](../sql.md) adds three driver feature sets and macros without changing the default HTTP dependency footprint. Check driver feature builds, file-backed migration history and live disposable backend contracts when upgrading SQLx.
