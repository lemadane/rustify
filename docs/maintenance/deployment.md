# Deployment and operations

The deployment example is a small operational reference, not a complete
authenticated business application. Build and exercise it locally:

```sh
cargo build -p rustify-web --example deployment --locked
python3 scripts/deployment-smoke.py
cargo run -p rustify-web --example deployment --locked
```

It binds 127.0.0.1:8080 by default, serves /health/live and /health/ready,
and uses JSON tracing. Set RUSTIFY_LISTEN explicitly for a container/interface.
OnReady enables readiness. SIGTERM/Ctrl-C disables readiness and returns 503 for
new business requests while liveness remains 200. After the propagation delay,
the server stops accepts, drains connections and runs OnClose. No database check
is hidden inside liveness; real applications should define which dependencies
gate startup/readiness and bound those probes.

RUSTIFY_DRAIN_DELAY_SECONDS defaults to 1 and accepts 0–60. This example uses a
five-second connection-drain budget plus a separate five-second cleanup budget.
The orchestrator grace must exceed propagation delay + both budgets + scheduling
margin. The supplied 15-second grace covers the default delay, not every allowed
override. Client retries must respect operation idempotency; shutdown is not a
transaction rollback.

## Containers and reverse proxies

```sh
docker compose -f deployment/compose.yaml up --build
docker compose -f deployment/compose.yaml stop
```

The Dockerfile builds with Rust 1.94 and runs a non-root binary. Compose binds the
host port to loopback, uses a read-only filesystem, drops capabilities and sets
CPU, memory, PID and shutdown limits. These values are example constraints, not
capacity recommendations. There is no baked-in database, secret, writable
application volume, or internal health-check executable. Configure external HTTP
readiness/liveness probes. Pin base-image digests and scan the final image for an
actual release. CI builds and smokes the image; local checks require Docker.

The nginx recipe is for a host-side proxy listening on 127.0.0.1:8081 and forwarding
to 127.0.0.1:8080. It bounds body/header time and deliberately strips forwarded
identity claims. Rustify peer-IP rate limiting sees the proxy, not the original
client; use an explicitly reviewed proxy-aware policy or enforce client rate
limits at the trusted proxy. Do not start trusting arbitrary X-Forwarded-For.

The recipe is HTTP on loopback. For public service, terminate TLS at a configured
trusted proxy/load balancer with deployment-owned certificates, or use Rustify's
explicit TLS configuration. Certificate provisioning, renewal, key distribution,
HTTP redirects and HSTS rollout are deployment responsibilities. Restrict direct
backend access. WebSocket upgrades, streaming/SSE buffering and long-lived
timeouts need route-specific proxy configuration; the generic recipe does not
claim to cover them.

## Observability, capacity and recovery

Framework tracing includes method, matched route template, status, request ID and
dispatcher duration. It does not include request payloads, headers or raw query
values. The nginx access log likewise omits URLs and credentials; error logging
is limited to critical events, which still require controlled access/retention.
Application panic hooks or third-party verbose logging can expose data separately.

Aggregate status/error rates and dispatcher latency; monitor active connections,
RSS, process CPU, file descriptors, queue rejections, SQLite busy/checkout time,
migration failures and shutdown duration at the application/platform layer.
These metrics and alerts are operational requirements, not built-in exporters.
Dispatcher completion is not remote receipt or full streaming duration.

Use the resource limits in [operations](../operations.md) and
[benchmark methodology](../release/benchmarks.md), then load-test your real
workload on representative isolated infrastructure. Do not size replicas from the
recorded development-host numbers. Memory session/rate-limit/cache stores and
jobs are local to each process; scale-out changes their semantics unless replaced
with explicit shared/durable adapters.

During an incident: stop unsafe rollout/admission, preserve sanitized diagnostics,
identify the deployed revision/features, restore service using a tested rollback
or backup, verify integrity/readiness, and record the regression. Do not run down
migrations or replace live database files automatically. Exercise backups,
dependency outages and bounded shutdown before deploying user data.
