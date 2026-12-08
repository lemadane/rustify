# Changelog

## Unreleased

- Add optional `session-auth`: explicit PrimalJS-compatible auth routes, scoped credential/current-user callbacks, CSRF and origin validation, and fresh-data session rotation.

- Add an independent optional `s3` integration with scoped bucket clients, lazy file handles, bounded object/JSON transfers, metadata, listing, deletion, and presigned URLs. See [S3 storage](docs/s3.md) for configuration and limits.

No crates have been published. This records development-snapshot changes.

### Compatibility changes

- Raise the workspace and generated-app minimum from Rust 1.85 to 1.94 for
  patched SQLx/SQLite dependencies.
- Upgrade SQLx 0.8.6 to 0.9.1, SQLite bindings to 0.39.x, and MCP SDK 0.8.5 to
  3.12.1. Applications using re-exported SDK types need the
  [upgrade guide](docs/maintenance/upgrading.md).
- Preserve the MCP adapter's explicit protocol target; the SDK suppresses
  responses to cancelled requests. Cancellation still drops handler futures.
- Require patched time parsing and replace unmaintained rustls-pemfile with
  Rustls pki-types. TlsConfig::from_pem remains available.

### Release and maintenance foundations

- Dependency audit evidence/remediation, internal security findings, package
  notice checks, fuzz harnesses and HTTP JSON/PostgreSQL benchmark evidence.
- Native deployment example with readiness, draining and cleanup tests;
  non-root container/Compose and nginx recipes.
- Saved manifest compatibility and persisted SQLx upgrade regressions.
- Support/EOL, compatibility, upgrade, deployment and security-response policies;
  CI and dependency-update configuration.

Publication, private security reporting, ownership and remaining environment
verification gates are listed in [release readiness](docs/release/README.md).

### SQL-first API and route hardening

- Added optional rustify-sql/rustify-sql-macros, SQLite/PostgreSQL/MySQL/MariaDB drivers, safe value interpolation, typed rows, struct writes, atomic bulk batches, fragments, lists, transactions/savepoints, SQL files, migrations and SQL CLI commands. SQLx checked macros use their native typed-pool syntax. See docs/sql.md for portable-type limits.
- Fuzzing found Matchit panics on the 26th ordinary parameter. Rustify now rejects excessive parameters and control characters before insertion; a named regression seed and deterministic test preserve this boundary.
