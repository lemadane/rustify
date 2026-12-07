# Rustify SQL

`rustify-sql` is an optional SQL-first API built on SQLx 0.9.1. It provides pooled
SQLite, PostgreSQL and MySQL/MariaDB connections without an ORM or JavaScript
runtime. SQLite is the crate default. Enable `postgres` or `mysql` for those
drivers. MariaDB uses a `mysql://` URL. Rustify's default HTTP build has no SQL
dependency; `rustify-web` exposes this API as `rustify_web::sql` with feature
`sql`, adding `sql-postgres` / `sql-mysql` as needed. Rust 1.94 is required.

```toml
[dependencies]
rustify-sql = { path = "../Rustify/crates/rustify-sql", features = ["postgres", "mysql"] }
```

These are unpublished workspace packages; adjust the local path. For a
PostgreSQL-only standalone dependency, set `default-features = false`.

## Connections and queries

```rust,no_run
use rustify_sql::{Sql, SqlRow, sql};

#[derive(SqlRow)]
struct User { id: i64, name: String }

# async fn example() -> rustify_sql::Result<()> {
let db = Sql::connect("sqlite::memory:").await?;
sql!(db, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)")
    .execute().await?;
let id = 1_i64;
let name = "Lemuel";
sql!(db, "INSERT INTO users (id, name) VALUES ({id}, {name})")
    .execute().await?;
let users = sql!(db, "SELECT id, name FROM users WHERE id = {id}")
    .fetch_all_as::<User>().await?;
db.close().await;
# Ok(()) }
```

`Sql::connect` uses up to five pooled connections, or one for a SQLite memory
URL. `connect_with(url, sqlx::any::AnyPoolOptions)` exposes pool limits and
acquisition deadlines. Use `sqlite://path?mode=rwc` to explicitly create a file.
Custom memory-database options must keep connections on the same database.
Clones share a pool; `close().await` closes it and waits for checked-out
connections. Transactions must be returned before close can finish.

`sql!` parses a literal template at compile time. `{name}` binds the variable;
`{ids*}` expands a borrowed collection into individually bound parameters.
PostgreSQL uses `$1`, `$2`, …; SQLite and MySQL use `?`. Strings, including hostile
SQL-looking strings, never become SQL source. Repeated variables are bound again.
The parser leaves quoted SQL and comments untouched, including PostgreSQL dollar
quotes. Do not put interpolation inside SQL quotes. Backslash string escapes and
native placeholders are rejected by the template parser; use bound strings or
SQLx directly for dialect-specific syntax. Use doubled braces for literal braces
outside SQL quotes. Only variable names, not arbitrary Rust expressions, are
accepted inside interpolation.

`fetch_all`, `fetch_one`, `fetch_optional` return SQLx `AnyRow`; import `Row` for
`try_get`. The `_as::<T>` variants use `#[derive(SqlRow)]`. Fields map by name;
`#[sql(rename = "database_column")]` overrides a field's column. Generics are
supported with decoding bounds. Missing columns and incompatible types return
errors. `fetch_one` returns the first row, or `RowNotFound`; it does not prove
uniqueness. `fetch_all` buffers results: use SQL limits/pagination for large data,
or SQLx streaming on `db.pool()`.

The portable type set is bool, i16/i32/i64, f32/f64, String/str, Vec<u8>/byte slices,
and nullable variants. Database type semantics still apply: `SqlRow` maps SQLite/MySQL integer-backed booleans from 0/1 (other integers fail); native PostgreSQL booleans are preserved. Raw `AnyRow::try_get` retains SQLx's own type behavior. Implement `SqlValue` for custom owned mappings.
MySQL/MariaDB TINYINT (including BOOLEAN) and MEDIUMINT result metadata are not supported by SQLx Any; select `CAST(active AS SIGNED) AS active` for those columns. Bound Rust booleans use signed 0/1 parameters on MySQL. Unsigned integers, JSON, UUID, decimal, date/time, arrays, enums and specialized
PostgreSQL types are not portable `Any` types. Cast into supported types, or use
SQLx's backend-specific pools/types through the `sqlx` re-export. JSON text is a
string, not an automatic native JSON binding.

## Composition and writes

```rust,ignore
use rustify_sql::{SqlInsert, SqlUpdate, identifier, sql_fragment, sql};
#[derive(SqlInsert)]
struct NewUser { name: String, email: Option<String> }
#[derive(SqlUpdate)]
struct Changes { name: String }

db.insert("users", &new_user).await?;
db.insert_many("users", &new_users).await?;
db.update("users", &changes).where_eq("id", user_id).execute().await?;

let condition = sql_fragment!("WHERE name = {name}");
let table = identifier("users");
let rows = sql!(db, "SELECT * FROM {table} {condition} AND id IN ({ids*})")
    .fetch_all().await?;
```

Fragments retain bound values and are renumbered when composed. Identifiers use
an explicit wrapper and backend-specific quote escaping. A string is always a
value, never a table name or SQL fragment. An identifier is a single component:
`identifier("schema.table")` quotes that entire name; interpolate schema and table
separately around a literal dot. Empty/NUL identifiers are rejected.

Empty lists return `RUSTIFY_SQL_001`; handle them explicitly before querying.
Updates require at least one `where_eq`, with multiple predicates joined by AND;
there is no implicit update-all. Equality with NULL follows SQL semantics; use a
SQL template with `IS NULL` when intended. Struct columns are quoted and values
are bound. `insert_many` splits at a conservative 999-parameter SQLite limit or
65,535 for PostgreSQL/MySQL, inside one transaction. Failed batches roll back all
batches. Limits on packet size, text length, time and server configuration still
apply. Empty bulk inserts return zero. SQLite builds with a custom lower variable
limit need smaller batches. Table arguments are single identifiers.

## Transactions, files and migrations

```rust,ignore
db.transaction(async |tx| {
    sql!(tx, "INSERT INTO orders (customer_id) VALUES ({customer_id})")
        .execute().await?;
    sql!(tx, "UPDATE products SET stock = stock - 1 WHERE id = {product_id}")
        .execute().await?;
    Ok(())
}).await?;

let mut tx = db.begin().await?;
let mut savepoint = tx.begin().await?;
sql!(savepoint, "UPDATE products SET stock = 10 WHERE id = {product_id}")
    .execute().await?;
savepoint.rollback().await?;
tx.commit().await?;

let user = rustify_sql::sql_file!(db, "sql/find_user.sql", user_id)
    .fetch_one_as::<User>().await?;
let migrations = rustify_sql::Migrator::new(std::path::Path::new("migrations")).await?;
db.migrate(&migrations).await?;
```

Transaction callbacks commit on success and roll back on errors. Dropped or
cancelled transactions queue rollback through SQLx; backend disconnects retain
normal database atomicity semantics. There is no implicit retry of transactions
or ambiguous commits. MySQL/MariaDB DDL may implicitly commit; transactional
rollback guarantees apply to transactional tables/statements, not all DDL.

SQL files resolve relative to the consuming package's Cargo.toml, are read at
compile time and tracked with `include_str!`. Their `{variable}` names must be in
scope; optional names following the filename are checked for Rust scope but do
not rename template parameters. Files are shipped with your source package.

Migrations use SQLx's numbered SQL files, checksum history, locking and
backend-specific migration behavior. `migrate` applies forward migrations and
validates history; it does not automatically create databases, generate changes,
undo destructive migrations or restore backups.

With the `framework` feature (enabled by `rustify-web/sql`),
`install(plugin, db, Some(migrator))` decorates the scope, applies migrations in
OnReady, and closes the pool in OnClose. Registration does no I/O; connect before
registration. A migration failure blocks listening and closes the pool. This is
an already-connected handle: direct queries/injection before server readiness do
not run migrations automatically. Put dependent workers in child scopes so they
close first. See the [runnable example](../crates/rustify-web/examples/sql.rs).
Keep database error details out of HTTP responses and application logs.

## Compile-time checking

The `checked` feature re-exports SQLx's genuine compile-time `query!` macro as
`sql_checked!`. It uses **SQLx syntax**, a typed SQLx pool, and `DATABASE_URL` or
SQLx offline metadata. It does not accept the `(db, "... {variable} ...")` syntax
of the runtime-portable template API. Example for SQLite:

```rust,ignore
use rustify_sql::sql_checked;
let row = sql_checked!("SELECT id FROM users WHERE id = ?", user_id)
    .fetch_one(&typed_sqlite_pool).await?;
```

SQLx-generated code requires a direct `sqlx = { version = "0.9.1", default-features = false, features = ["runtime-tokio", "sqlite", "macros"] }` dependency in the consuming package (replace `sqlite` for your backend). The re-export alone cannot satisfy its absolute crate paths. SQLx validates against
the selected schema at build time; schema changes require refreshed metadata.
Use SQLx's `cargo sqlx prepare` workflow for offline builds. No custom schema
validator or automatic cross-database SQL translation is claimed. The repository
smoke script compiles a valid column and proves that an absent column fails.
The ordinary `sql!` macro checks template structure and Rust bind types; the
server validates SQL syntax, tables and columns at runtime.

## Agent-facing CLI

Build with `cargo build -p rustify-cli --features sql`. The existing manifest
commands remain available without the SQL feature. Set `RUSTIFY_DATABASE_URL` in
the environment, then use:

```sh
rustify sql migrate --dir migrations --json
rustify sql schema --json
rustify sql validate --file query.sql --json
rustify sql explain --file query.sql --json
rustify sql generate --table users --json
rustify sql lint --file query.sql --json
```

CLI files contain native SQL, not Rust `{variable}` templates. Files are limited
to 1 MiB. Validate uses database prepare without executing the statement;
parameter inference follows the database. Validate/explain accept one statement
and conservatively reject embedded semicolons, even inside strings/comments.
Explain prepends EXPLAIN (SQLite: EXPLAIN QUERY PLAN), never ANALYZE, and accepts
SELECT/WITH/INSERT/UPDATE/DELETE. Plans require fully specified SQL; no CLI bind
argument interface is provided. Use a read-only least-privilege database account
for inspection: database planning functions can still have database-defined
behavior. Do not feed untrusted SQL to database administration tools.

Schema reports tables, columns and declared types in the current schema/database,
with a 10,000-column cap; it is not a complete DDL export. Generate emits JSON
containing a `GeneratedRow` Rust struct with explicit column mappings and
conservative Option types because portable prepared-statement metadata does not expose nullability. Review and rename generated
`field_N` names before saving; unsupported portable types fail explicitly. Lint
is offline lexical advice only and may flag comments/strings; it is neither a
SQL parser nor an injection/safety validator. These commands do not log URLs or
raw database errors. Migrate is an explicit write operation and applies files to
the database selected by the environment.

## Verification and boundaries

Run `cargo test --workspace --all-features --locked`,
`python3 scripts/sql-postgres-smoke.py` (private disposable PostgreSQL 16 cluster),
`python3 scripts/sql-mariadb-smoke.py` (private socket-only MariaDB),
and `python3 scripts/sql-checked-smoke.py`. The external backend contract test is
explicitly ignored by normal tests and requires a disposable
`RUSTIFY_SQL_TEST_URL`; CI supplies PostgreSQL, MySQL and MariaDB service tests.
Local verification status is recorded in the release review; CI configuration is
not evidence that a remote run passed.

This module does not implement Bun's JavaScript object shorthand, distributed
transactions, native JSON/array bindings, COPY/LISTEN/NOTIFY wrappers, a full ORM,
or compile-time schema validation of portable dynamic fragments. SQLx remains
available for backend-specific features. There are no automatic database retries,
query-result caching or schema mutations inferred from Rust structs.
