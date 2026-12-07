# Upgrade guide: pre-release Phase 6/8 to Phase 7/9

This is a tested development-snapshot transition, not a migration between
published Rustify versions. Save the old source/lockfile and back up persistent
application data before changing dependencies.

## Compiler and dependency changes

1. Install Rust 1.94 or newer and update application/CI toolchain settings.
   The former Rust 1.85 minimum no longer covers the workspace: patched SQLite
   integration uses SQLx 0.9.1, whose minimum is 1.94.
2. Update the local Rustify checkout and resolve the application's Cargo.lock.
   Scaffolds now declare Rust 1.94. Run cargo check/test on all enabled features.
3. Check code using the re-exported SQLx and MCP SDK APIs. These are external
   public types, so SDK upgrades can affect applications even when Rustify's
   function signatures are unchanged.
4. Re-export manifests from the rebuilt application and run CLI validate.
   Continue using manifest version 4; do not edit a legacy version number to
   pretend it contains new metadata. Existing versions 1–4 remain readable.
5. Run application authorization, streaming, database and shutdown checks in a
   staging environment with the same proxy, storage and feature configuration.

| Change | Application action |
| --- | --- |
| SQLx 0.8.6 → 0.9.1 | Review upstream 0.9 API changes if using the re-export directly; compile SQL/row types and test real database operations. Rustify's Sqlite lifecycle API is retained. |
| Bundled SQLite 0.30.1 bindings → 0.39.x | Rebuild native dependencies. Do not open database/WAL files supplied by untrusted parties. |
| MCP SDK 0.8.5 → 3.12.1 | SDK users must account for renamed request types (Params), ContentBlock, builder-based non-exhaustive model construction and CallToolResponse. Rustify's explicit tool/authorization API remains; tested adapter protocol stays 2025-03-26. The SDK now suppresses cancelled-call responses; clients must not wait for an isError response after cancelling. |
| time ≥0.3.47 | Patched parsing required through security dependencies; no Rustify cookie/session API change. |
| TLS PEM loading | Uses Rustls pki-types instead of unmaintained rustls-pemfile; TlsConfig::from_pem signature remains unchanged. |

See the [recorded audit remediation](../release/security-review.md). The fixed
dependencies are selected by manifests/lockfile; downstream applications must
also update and audit their own resolved graph.

## SQLite migration-history continuity

The regression fixture under
[sqlx-08](../../crates/rustify-ecosystem/tests/fixtures/sqlx-08/README.md) was produced
by the earlier SQLx 0.8.6 application. The current test imports its persisted
migration history and user row, validates the original checksum through SQLx 0.9,
writes a new row and reopens successfully. Run:

```sh
cargo test -p rustify-ecosystem --features sqlite sqlx_08_history_and_rows_survive_09_upgrade --locked
```

This validates that fixture, not every possible schema, extension or SQLx API.
Keep existing migration files byte-for-byte unchanged; add a forward migration
for schema changes. Test on a restored backup. Run the existing sqlite_app
--migrate mode before serving if using that example's deployment pattern.

For live SQLite backups use the SQLite backup API or an application-controlled
consistent snapshot; copying only a live .sqlite file can omit WAL data. Stop
writers and verify a restore before relying on a backup. A rollback requires a
compatible application and schema or an explicitly tested backup restore;
downgrading the executable does not reverse a migration or external side effects.
Do not automatically reintroduce vulnerable dependencies as a rollback strategy.
