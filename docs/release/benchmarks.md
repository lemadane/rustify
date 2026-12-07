# Business workload measurements

Build the isolated harness with
`cargo build --manifest-path benchmarks/Cargo.toml --release --locked`, then run
`python3 benchmarks/run.py --requests-per-worker 500 --concurrency 1 8 32`.
Requires Linux, Python 3.11+, and PostgreSQL 16 binaries; set PG_BIN if needed.
The runner initializes a new mode-0700 temporary cluster, disables PostgreSQL TCP,
uses a private Unix socket, and stops/removes only that cluster. It never uses an
existing application database. The server should only be run through this runner.

Both endpoints deserialize the same three-line invoice and return the same
computed total (4,749 cents). /json performs arithmetic and serialization.
/crud additionally uses one of 16 connections, begins a transaction, inserts the
invoice, reads its total, updates it, deletes it, and commits. PostgreSQL keeps
default durability settings. Every measured response must have status 200 and
the expected JSON body; failures abort the run instead of appearing as success.
The workload uses parameterized SQL. This is application-level PostgreSQL
integration using tokio-postgres directly; the separate Rustify SQL API is not exercised by this benchmark.

Each endpoint receives 100 warmup requests. Each measurement uses HTTP/1.1
keep-alive, no TLS/authentication/schema hooks, closed-loop Python worker threads
and the configured requests per worker. The JSON result file records timestamp,
CPU, available memory, kernel, Rust compiler, PostgreSQL version, concurrency,
request count, elapsed time, throughput, and nearest-rank-like empirical
p50/p95/p99 latency (sorted sample index floor(N*p), capped at N-1).
CPU seconds are from the server's /proc stat; peak RSS is the server's lifetime
high-water mark, not a resettable per-trial allocation metric. Database and load
generator CPU/RSS are not included in these server metrics.

This is a reproducible baseline, not a capacity or comparative performance claim.
The recorded run used a development host with desktop/build processes active.
The Python generator and server share a host; the generator can dominate measured
latency/throughput. Closed-loop load has coordinated omission and no arrival-rate
SLO claim. Pool serialization, PostgreSQL fsync and local socket costs are part of
the CRUD workload. Repeat trials on an idle dedicated host with an independent
load generator for publishable capacity conclusions. No Fastify/Axum/Actix numbers
are inferred. A comparison must implement the same invoice payload, transaction,
durability, connection count, validation/auth policy, toolchains and load.

The local host has perf_event_paranoid=4 and rejected `perf stat -e task-clock true`.
No profile-driven framework optimization is claimed. On an authorized profiling
host, use a release build with debug symbols and `perf record -g -p <server-pid>`
during the same workload; save the command, profile, revision, and before/after
results. Optimize only an observed hotspot and rerun correctness checks.

## Recorded local run

[Machine-readable results](benchmark-results.json) contain the exact environment and measurements. All 41,000 measured responses passed status/body checks (plus 200 warmup requests).

| Endpoint | Concurrency | Requests/s | p50 ms | p95 ms | p99 ms | Server CPU s | Peak RSS KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| /json | 1 | 1742.9 | 0.53 | 0.73 | 0.81 | 0.11 | 6840 |
| /json | 8 | 1247.3 | 5.14 | 15.34 | 21.80 | 1.09 | 7344 |
| /json | 32 | 1465.3 | 17.61 | 48.75 | 77.17 | 4.20 | 8696 |
| /crud | 1 | 243.8 | 3.76 | 6.54 | 12.79 | 0.66 | 8828 |
| /crud | 8 | 1264.4 | 6.06 | 9.00 | 10.87 | 4.75 | 8852 |
| /crud | 32 | 1137.4 | 24.49 | 57.29 | 77.91 | 19.95 | 10452 |
