# Fuzzing

Install nightly Rust and cargo-fuzz 0.13.2. From the repository root:

```sh
cargo +nightly fuzz run boundaries -- -max_total_time=30 -max_len=4096 -timeout=5
cargo +nightly fuzz run http1 -- -max_total_time=30 -max_len=4096 -timeout=5
```

cargo-fuzz enables libFuzzer and AddressSanitizer. Commit minimized seed inputs and
regressions; generated corpus expansion and artifacts need review before commit.
Use longer campaigns on dedicated hosts before release.

boundaries exercises route registration, manifest decoding/validation/OpenAPI,
URI/header builder rejection, request dispatch and percent decoding. It deliberately
accepts ordinary validation errors; panics, sanitizer findings and hangs fail the
campaign. Input is capped at 4 KiB. Seeds include valid manifests so mutation can
reach validators, not only JSON syntax rejection.

http1 sends bytes to an actual ephemeral loopback listener, half-closes the client,
and reads a bounded response. It exercises malformed framing and JSON input
through Hyper and Rustify. Each exchange has a 100 ms deadline; shutdown is joined
or explicitly cancelled after 200 ms. These harness limits make incomplete wire
messages tractable; they do not assert all malicious traffic finishes within that
time in production. Handler panics intentionally contained by the framework
remain contained; this is not an exhaustive panic oracle for every spawned task.

Coverage excludes TLS negotiation, HTTP/2, WebSocket frames, multipart and arbitrary
MCP wire frames; their deterministic transport tests remain necessary. Expand
fuzz campaigns for those boundaries before making comprehensive coverage claims.

On the development host, ASan initialization conflicts with preloaded
liboneagentproc.so before either target runs. Local campaigns therefore used
--sanitizer none without altering host monitoring. A later campaign found a Matchit panic at 26 named route parameters. Rustify now rejects excessive parameters before insertion; `corpus/boundaries/too-many-parameters` and a deterministic test preserve the minimized regression. After the fix both targets completed without crashes: boundaries 204,923 executions and http1 24,382 executions, 31 seconds each.
These are libFuzzer coverage-guided smoke runs, not successful ASan runs.
ASan execution on a compatible host remains a release verification gate.
