# Release readiness

Phase 7 adds reproducible checks and evidence. It does not publish packages or
certify production security. The release candidate remains **not publishable**
until the gates below are resolved.

Run from the repository root with Rust stable, a C compiler, Python 3.11+, and
cargo-audit 0.23.0 installed:

```sh
./scripts/release-check.sh
CARGO_TARGET_DIR=/tmp/rustify-msrv-target cargo +1.94.0 check --workspace --all-targets --all-features --locked
cargo +nightly fuzz run boundaries -- -max_total_time=30 -max_len=4096 -timeout=5
cargo +nightly fuzz run http1 -- -max_total_time=30 -max_len=4096 -timeout=5
cargo build --manifest-path benchmarks/Cargo.toml --release --locked
python3 benchmarks/run.py
```

Install cargo-fuzz 0.13.2 for fuzzing. The fuzz and benchmark tools have separate,
committed lockfiles and are not published framework crates. Stable/MSRV checks
apply to the main workspace; the developer tools require their own current
toolchains. CI checks the workspace, feature combinations, scaffolds, packages,
dependencies and short fuzz campaigns. Scheduled checks catch new advisories;
a successful historical run is not a permanent security guarantee.

## Public compatibility

The prospective version is 0.1.0; all eight crate versions move together initially.
Rust 1.94 and Edition 2024 are the framework minimum. HTTP feature defaults remain
empty; the standalone SQL crate defaults to SQLite; optional integrations must build independently. Before publication,
breaking API changes are possible. After publication, follow Cargo semver for
0.x releases: breaking public changes require a minor version increment, fixes
require a patch release, and MSRV increases must be announced.

Manifest export is version 4; validation understands 1–4 and rejects unknown
versions. OpenAPI requires 3/4. Keep diagnostic codes stable; new diagnostics may
be added, but do not promise stable human-readable messages. HTTP response
framing, scope boundaries, offline schemas and cleanup behavior are compatibility
contracts, not merely implementation details. See the API, schemas, security,
transport, ecosystem and tooling guides for explicit limitations.

## Publication gates

- Resolve ownership or rename `rustify-cli`: the name is occupied. Check
  [the timestamped registry response](crate-names.json) again immediately before
  release. A 404 is not a reservation, and an occupied name does not prove ownership.
- Select a canonical repository and add its real URL to package metadata. Set up
  a private security reporting channel and identify a release/security owner.
- Complete ASan campaigns on a compatible host; local host monitoring conflicts
  with ASan initialization. Unsanitized local campaigns passed but do not replace it.
- Review [security findings](security-review.md), audit evidence and exceptions;
  resolve release-blocking findings. An internal review is not an independent audit.
- Review [benchmark methodology and results](benchmarks.md). Obtain permission
  for CPU profiling on an appropriate host before claiming profile-led tuning.
- Review source provenance, root MIT license and third-party notices. Every crate
  includes its own license, notices and README; the OpenAPI fixture includes its
  Apache license. Dependency license expressions need release-owner legal review.
- Run the complete checks on the exact source to release; use a clean versioned
  checkout, record revision/toolchain/lockfile hashes, and review package contents.
- Obtain explicit publication authorization. Publish in dependency order:
  core and SQL macros; security/ecosystem/tooling/SQL; web/CLI. Recheck each registry dependency and
  run publish dry-runs before upload. No automated job publishes or uses registry
  credentials. Decide the final CLI name before performing any upload.

Packaging uses Cargo's workspace package support so unpublished workspace
dependencies can be verified together. It is a local packaging/build check,
not proof of registry ownership or publish authorization.

Local package verification uses a fresh temporary registry with reused dependency artifacts to prevent Cargo from reusing stale unpublished same-version packages. The archive checker compares packaged Rust sources with the workspace in addition to checking licenses and normalized dependencies. Artifacts remain under the reported `target/package-check.*/package` directory for review.

[Recorded local verification](verification.json) lists completed checks, lockfile/package hashes, live backend versions, and checks not performed locally. Runtime-portable SQL templates and SQLx compile-time macros have distinct guarantees; see [the SQL guide](../sql.md).
