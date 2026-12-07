#!/usr/bin/env bash
# A fresh staging registry avoids stale same-version unpublished package caches.
set -euo pipefail
package_root="${CARGO_TARGET_DIR:-target}"
mkdir -p "$package_root"
package_target="$(mktemp -d "$package_root/package-check.XXXXXX")"
# Reuse dependency artifacts while keeping the temporary registry identity fresh.
mkdir -p "$package_root/debug"
package_debug="$(cd "$package_root/debug" && pwd)"
ln -s "$package_debug" "$package_target/debug"
cargo package --workspace --all-features --allow-dirty --locked --target-dir "$package_target"
CARGO_TARGET_DIR="$package_target" python3 scripts/check-packages.py
printf 'Verified package artifacts: %s/package\n' "$package_target"
