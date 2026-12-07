# SQLx 0.8 migration-history fixture

Generated on 2026-12-08 using the pre-upgrade Rustify sqlite_app binary linked with
SQLx 0.8.6, running --migrate against the adjacent migration in a new temporary
database. One application row was inserted, then Python sqlite3.iterdump exported
the database including SQLx's migration history and checksum. The SQL dump contains
only synthetic test data. It is not an untrusted downloaded database.

The SQLx 0.9 integration test imports this exact dump, revalidates the original
migration checksum, verifies the old row, writes a new row, and reopens the pool.
This tests the particular migration-history upgrade; it does not promise that
arbitrary application schemas or SQLx public API changes are compatible.
