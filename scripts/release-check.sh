#!/usr/bin/env bash
# Run from the repository root. This never publishes or modifies a registry.
set -euo pipefail
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps --locked
cargo audit
cargo audit --file fuzz/Cargo.lock
cargo audit --file benchmarks/Cargo.lock
./scripts/package-workspace.sh
