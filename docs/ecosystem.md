# Application ecosystem: SQLite, migrations, jobs, cache, and templates

Phase 8 adds the optional `rustify-ecosystem` package, maintained alongside the other workspace crates. Enable individual `rustify-web` features (`sqlite`, `jobs`, `cache`, `templates`) or the `ecosystem` bundle. Core and default web applications do not compile SQLx or MiniJinja. All registrations are explicit functions on a `Plugin`; services stay in that scope and its descendants. Each integration rejects a duplicate visible service when installed. Registration opens no connections and spawns no workers.

This is the first selected integration set. This crate does not include PostgreSQL/MySQL, Redis, external queue brokers, ORM adapters, or distributed coordination. The separate optional [Rustify SQL API](sql.md) now supplies PostgreSQL/MySQL/MariaDB alongside SQLite. Phase 6 now builds on this renderer for its SSR example; Phase 7 release checks and Phase 9 maintenance guidance are available; publication gates remain open. Rendering uses `Reply::html` and makes no release-readiness claim.

## Compatibility and ownership

| Integration | Selected implementation | Ownership and scope |
| --- | --- | --- |
| Database / migrations | SQLx 0.9.1, bundled SQLite | Workspace owns lifecycle adapter; application owns SQL, schema, migration files, backups, and deployment ordering |
| Jobs | Tokio 1 bounded channel, one async worker | Workspace owns admission/retry/shutdown; application owns idempotent job effects and outcome handling |
| Cache | Bounded process-local byte map | Workspace owns TTL and invalidation API; application owns keys, cache policy, and invalidation after writes |
| HTML templates | MiniJinja 2 (minimum 2.18; lockfile 2.24.0) | Workspace owns bounded rendering adapter; application owns trusted templates and context |

Rustify's declared minimum remains Rust 1.94. Edition 2024, the lockfile, feature checks, real SQLite tests, and the workspace MSRV CI job define the tested compatibility boundary. SQLx's bundled SQLite needs a C toolchain. No external daemon is needed for these selected integrations. Supporting additional databases or distributed infrastructure requires adapters and service-specific tests, not just changing a feature name.

## SQLite and migrations

`sqlite::Sqlite::new(connect_options, pool_options, migrations)` constructs a shared service without I/O. Pass SQLx `SqliteConnectOptions`, `SqlitePoolOptions`, and an optional `Migrator`; SQLx is re-exported under `ecosystem::sqlite::sqlx` so application queries use the same types.

`sqlite(plugin, database)` installs the service plus `OnReady` and `OnClose` hooks. Startup establishes a connection, applies pending migrations, and validates applied migration checksums before `database.pool()` becomes available. Failure stops startup. A started instance is single-use: successful `start()` is idempotent, but a failed/cancelled start is not retried implicitly, and a closed service cannot restart. Construct a new service to restart. Partial startup retains the pool for cleanup. Call `close()` after manually managed startup, including failure/cancellation.

`pool()` returns a SQLx pool clone only when ready. SQLx controls the actual connection limit, acquisition timeout, busy timeout, file creation policy, pragmas, and transaction behavior through the supplied options. Use `max_connections(1)` for a simple private in-memory test database; file databases are used in our persistence tests. Pool close rejects future acquisition, including through previously returned clones, and waits for checked-out connections to return. It does not forcibly interrupt application code holding a connection.

The framework bounds startup and individual close hooks with `Config::request_timeout`, and the entire close sequence with `Config::shutdown_timeout`. Account for migration duration, worker drain time, and outstanding transactions when setting these budgets. For large migrations, use a separate deployment migration step before starting replicas.

Use SQLx's native migration format: increasing numeric version, underscore, description, `.sql`, for example `2_add_note_title.sql`. `Migrator::new(path).await` loads a directory at runtime; distribute that directory with the application. Applications can alternatively enable SQLx's macro support and embed migrations themselves. Rustify does not add a separate migration history format or implicit schema synchronization.

The notes example includes `1_notes.sql`. Run it from the workspace root:

```sh
RUSTIFY_SQLITE_PATH=/tmp/rustify-notes.sqlite cargo run -p rustify-web --features ecosystem --example sqlite_app -- --migrate
RUSTIFY_SQLITE_PATH=/tmp/rustify-notes.sqlite cargo run -p rustify-web --features ecosystem --example sqlite_app
```

`--migrate` connects, applies/validates migrations, closes the pool, and exits without listening. Normal serving also validates/applies them before accepting HTTP. Repeating either command does not reapply completed migrations. `RUSTIFY_MIGRATIONS` optionally selects a migration directory; the default is the example's directory in the source checkout. Keep old applied files unchanged and add a new migration for each schema change. A changed checksum, missing applied migration, or invalid SQL fails startup using `RUSTIFY_MIGRATION_001`. Database connection/lifecycle failures use `RUSTIFY_SQLITE_001`; errors do not embed SQL text or file paths.

SQLx owns migration transaction/history semantics. Tests verify rollback of a failing SQLite migration and rejection of changed checksums. Coordinate migration execution during deployment; this adapter adds no cross-process election or online schema-change guarantee. Destructive changes and down migrations are explicit application/deployment operations; the example only runs forward migrations. Use the selected version's [SQLx Migrator API](https://docs.rs/sqlx/0.9.1/sqlx/migrate/struct.Migrator.html) for custom workflows.

## Transactions and the runnable application

The complete [SQLite application](../crates/rustify-web/examples/sqlite_app.rs) provides:

| Endpoint | Behavior |
| --- | --- |
| `GET /` | Render the latest 100 notes as escaped HTML |
| `GET /notes` | Return the latest 100 notes, caching for 10 seconds |
| `POST /notes` | Validate JSON, insert a note and audit record in one transaction, invalidate cache after commit |
| `DELETE /notes/{id}` | Delete and audit in one transaction; return 404 when absent |
| `POST /warm-cache` | Submit best-effort cache warming; 202 means accepted, not completed |

```sh
curl -i http://127.0.0.1:3000/notes -H 'Content-Type: application/json' -d '{"body":"Hello SQLite"}'
curl http://127.0.0.1:3000/notes
curl http://127.0.0.1:3000/
curl -i -X POST http://127.0.0.1:3000/warm-cache
curl -i -X DELETE http://127.0.0.1:3000/notes/1
```

It listens on loopback port 3000 and has no authentication; it is a local infrastructure demonstration. The default database is `rustify-example.sqlite` in the working directory. Notes and audit records survive restarts; cache and jobs do not. Note text is bound as a SQL parameter. The transaction commits before cache invalidation and before the HTTP response. Request cancellation does not undo a transaction already committed, and response delivery is not proof of commit or non-commit; applications needing safe client retries should add idempotency keys. SQLx rolls back an uncommitted transaction when it is dropped.

The database lives in a parent plugin and the job worker in its child. This makes workers drain before database close. Scope dependencies do not transfer sibling services; nesting is deliberate. Injection does not run application hooks: initialize retained database/job handles explicitly in tests and close them afterwards, or exercise `serve` with an ephemeral listener. The integration suite tests both injection readiness rejection and actual HTTP startup/shutdown.

## Background jobs

`Jobs::new(JobConfig, handler)` constructs a bounded FIFO queue. `jobs(plugin, queue)` starts one worker on readiness and closes it on shutdown. `start()` also supports explicit test setup. `submit(json_value)` is nonblocking and returns a `JobTicket`, or `RUSTIFY_JOB_001` with 503 for a full, unstarted, or closed queue or invalid/oversized payload.

Defaults: 128 waiting jobs plus one running job, 16 KiB serialized JSON payload limit, three total attempts, fixed one-second delay between attempts, 30-second attempt timeout, and five-second shutdown drain deadline. Limits must be positive except the retry delay, which can be zero. Payload validation measures JSON bytes, not allocator overhead or retained input capacity; this is not a strict heap-byte budget. Outstanding tickets are caller-owned.

Retries occupy the single worker before the next queued job. Errors, unwind panics, and attempt timeouts are retried up to the configured total. `ticket.outcome().await` yields `Completed`, `Failed`, `TimedOut`, `Panicked`, or `Cancelled`, plus the attempt count. Errors and payloads are not logged by the adapter or retained in a history; application handlers own detailed failure reporting. Rust's process panic hook still runs for unwind panics. Abort-on-panic builds cannot recover from panics. Dropping the ticket does not cancel the job.

Shutdown stops admission and drains accepted jobs including retries. At the deadline, it aborts and joins the worker, reports an error, and remaining tickets receive `Cancelled`. Queued jobs have zero attempts. Cancelling the close future or dropping the last queue owner also aborts the worker; cancellation is cooperative and is completed when Tokio next polls the task. There is no detached per-attempt task. Jobs must yield; blocking code and CPU loops cannot be preempted by these deadlines.

This queue is process-local and nondurable. It provides no broker, schedule/cron, cross-process delivery, dead-letter store, or exactly-once execution. Retries can repeat partial effects. Cancellation cannot reverse database commits or external calls. Use idempotent handlers. Do not assume a database commit and queue submission are atomic; a durable outbox/broker is needed for business-critical delivery. The example only queues disposable cache warming.

## Cache behavior

`MemoryCache::new(max_entries, max_value_bytes)` stores byte values under nonempty UTF-8 keys up to 1024 bytes. Clone handles share state; distinct instances are independent. `cache(plugin, cache)` installs it as a scoped service.

`insert(key, bytes, ttl)` sets an absolute positive expiration from insertion; replacement resets it, reads do not. Expired values are unavailable immediately at lookup. Entries are removed lazily on lookup or insertion, with no cleanup task. Insertion prunes expired entries, then rejects new keys at capacity (`RUSTIFY_CACHE_002`) rather than evicting live values. Key/value/TTL failures use `RUSTIFY_CACHE_001`. Values are copied into the store to avoid retaining a large allocation through a small slice. Count and per-entry bounds constrain stored data; returned clones can outlive invalidation and are caller-owned.

`invalidate(key)` and `clear()` remove entries. For read-through caching, capture `token()` **before** querying the database, then call `insert_if_current(..., &token)`. Any invalidation changes the shared token, even for an absent/different key; stale fills return `false`. This conservative check prevents a slow query from undoing invalidation. It does not make cache reads and database commits one atomic transaction. Reads can see old values during the commit/invalidation interval, and writers outside this process remain invisible until TTL expiry. Use application coordination or skip the cache where stronger consistency is needed. Never omit tenant/authorization dimensions from keys that cache scoped data.

## HTML templates

`Templates::new(sources, max_output_bytes, fuel)` compiles named static template sources before registration. `templates(plugin, renderer)` installs a shared immutable renderer. `render(name, serializable_context)` returns HTML for `reply.html(...)`.

All names use HTML autoescaping, including names without `.html`; undefined values are strict errors. Duplicate names, syntax errors, missing templates/values, exhausted VM fuel, and output overflow return `RUSTIFY_TEMPLATE_001`. Output is written into a bounded buffer. Compilation and context serialization allocations are outside that output limit; VM fuel bounds instructions, not every allocation or the wall-clock duration of a built-in operation. Rendering is synchronous. Keep templates and contexts appropriately sized.

Sources are trusted application code. There is no filesystem loader, user-supplied template execution, hot reload, asset pipeline, or JavaScript runtime. Authors can intentionally override escaping with MiniJinja's `safe` filter or autoescape blocks; do not apply those to untrusted data. HTML escaping alone is not URL policy or a JavaScript/CSS sanitizer. See [MiniJinja's environment API](https://docs.rs/minijinja/2.24.0/minijinja/struct.Environment.html).

## Validation

The integration tests use real temporary SQLite files: migration idempotence/checksums/failure rollback, persistence across restart, transaction commit/rollback, scope isolation, startup gating over HTTP, and dependent worker/database shutdown. Job tests cover admission bounds, retries, errors/panics/timeouts, draining, cancellation, and owner drop. Cache tests use a controlled clock for TTL and stale-fill rejection. Templates test escaping, strict values, syntax, output, and fuel limits.

Run `cargo test -p rustify-ecosystem --all-features --locked` and the workspace checks in [CONTRIBUTING.md](../CONTRIBUTING.md). CI also checks each integration feature independently. The selected local cache/job implementations require no external-service mocks; future distributed adapters must be tested against their actual services.

## Optional S3 storage

The independent `s3` feature adds S3-compatible bucket clients and lazy file
handles. It is not included in the `ecosystem` bundle. See [S3 storage](s3.md).
