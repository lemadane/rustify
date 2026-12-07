# rustify-cli

Rust formatting, offline Rustify manifest inspection, validation, OpenAPI export and project scaffolding.

Install locally with `cargo install --path crates/rustify-cli --locked` from the
workspace root, and install the formatting engine with `rustup component add rustfmt`.

```sh
rustify fmt                         # Format the current Cargo workspace in place
rustify fmt --check                 # Check formatting without writing files
rustify fmt src/main.rs             # Format explicit Rust files
rustify fmt --stdin < src/main.rs   # Print formatted source
rustify fmt --help
```

Formatting delegates to the installed `cargo fmt`/`rustfmt`; no editor or extension
is required. Project rustfmt configuration is respected. Standalone files and stdin
default to Edition 2024; use `--edition` to override. Workspace editions come from Cargo.

Early development; API stability is not promised before a public release. Package names are provisional. See the workspace README and docs for usage and operational limits.
