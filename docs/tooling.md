# OpenAPI, static files, scaffolding, SSR, and MCP

Phase 6 adds the optional `rustify-tooling` crate and extends the `rustify` CLI. All capabilities are explicit; exporting a manifest does not expose an HTTP route or an MCP tool.

| `rustify-web` feature | Capability |
| --- | --- |
| `openapi` | OpenAPI 3.1.1 generation and offline manifest diagnostics |
| `static-files` | Contained file serving, MIME types, validators, and bounded reads |
| `tooling` | Bundle of `openapi` and `static-files` |
| `templates` | Phase 8 MiniJinja renderer, used by the native SSR example |
| `mcp` | Explicit authorized local stdio tools using the official Rust SDK |

Default HTTP applications do not depend on `rustify-tooling`, cap-std, or the MCP SDK. The CLI depends on the OpenAPI subset only. The workspace owns this package and tests the declared Rust 1.94 minimum. The lockfile selects cap-std 3.4.6 and rmcp 3.12.1; the adapter explicitly restricts negotiation to MCP 2025-03-26. This is a tested compatibility target, not a claim of support for every later MCP revision.

## Rust code formatting

`rustify fmt` provides a terminal-only formatting command using the installed Rust
toolchain's `cargo fmt` and `rustfmt`. It follows standard Rust formatting, including
syntax-aware handling of Rustify handlers, async closures, attributes and macros.
It does not apply the Accent reference project's Java-specific layout rules or
format SQL/HTML inside Rust string literals.

```sh
rustup component add rustfmt
cargo install --path crates/rustify-cli --locked

rustify fmt
rustify fmt --check
rustify fmt --manifest-path /path/to/app/Cargo.toml
rustify fmt src/main.rs src/handlers.rs
rustify fmt --check src/main.rs
rustify fmt --stdin < src/main.rs
rustify fmt --stdin --check < src/main.rs
rustify fmt --edition 2021 legacy.rs
rustify fmt --config-path rustfmt.toml src/main.rs
```

Without explicit files, this runs `cargo fmt --all`: workspace packages and local
path dependencies are formatted in place, with editions read from Cargo manifests.
Explicit files use rustfmt directly and also follow out-of-line `mod` declarations;
this is not a recursive directory scan. Standalone files/stdin default to Edition
2024. Pass `--` before a filename beginning with a dash. Paths with spaces are supported.

`--stdin` emits only formatted source to stdout. `--check` never writes source files:
file/workspace checks print rustfmt differences, while stdin checks compare bytes
and report `stdin needs formatting` on stderr. Stdin check mode buffers the original
and formatted source in memory. Exit status is zero on success and nonzero for
formatting differences or errors. Other formatter output and exit codes are passed
through. Argument errors use `RUSTIFY_FMT_001`; failure to launch the formatter uses
`RUSTIFY_FMT_002`. Cargo/rustfmt supply their own toolchain and parsing diagnostics.

Existing `rustfmt.toml`/`.rustfmt.toml` settings and toolchain selection are respected;
`--config-path` explicitly selects a configuration file. Pin the Rust toolchain in
your application to keep developer and CI output aligned. Formatting is idempotent
for a fixed toolchain/configuration. File writes follow rustfmt's behavior and are
not an all-or-nothing transaction across a project. No build or application execution
is required. No VS Code extension or Java runtime is involved.

## OpenAPI export

```sh
mkdir -p .rustify
cargo run -p rustify-web --example users -- .rustify/manifest.json
cargo run -p rustify-cli -- openapi --manifest .rustify/manifest.json --api-version 0.1.0 > .rustify/openapi.json
cargo run -p rustify-cli -- diagnose --manifest .rustify/manifest.json
```

The library entry point is `tooling::openapi::generate(&manifest, OpenApiOptions)`. It returns `OpenApiOutput { document, diagnostics }`; `document` is a Serde JSON value suitable for writing to disk or serving through an explicitly registered handler. The CLI prints the document itself. `--json` selects compact JSON; pretty JSON is the default. API version defaults to `0.1.0` and is independent of the framework version.

Export first validates the manifest's structure, scopes, dependencies, route registration, and offline schemas. Generation requires manifest version 3 or 4, which declare runtime-enforced contracts. Existing inspection/validation still accepts versions 1–4. No source scanning, schema fetching, or application execution occurs.

Supported mappings:

- Registered HTTP methods and path templates, descriptions, scope IDs, and unique generated operation IDs. GET's implicit HEAD fallback is not synthesized as a separate operation.
- Declared JSON request bodies and status-specific JSON response contracts.
- The default success contract as `2XX`, with explicit bodyless `204` and `205` overrides. Explicit HEAD operations omit response content. Undeclared statuses use a description-only default response; output types are never guessed.
- JSON Schema 2020-12, including Boolean schemas, nested `$defs`, and document-local JSON Pointer references. References are relocated into separate component schemas. JSON values inside `const`, `enum`, and examples are preserved as data.
- Explicit object parameter containers with string path/query/header properties. Path parameters without a declared schema are documented as required strings. Runtime performs no numeric/Boolean coercion.

The complete parameter-container schema is retained in `x-rustify-path-schema`, `x-rustify-query-schema`, or `x-rustify-header-schema`. OpenAPI's separate parameter objects cannot fully describe rejection of unknown keys; clients needing that rule must also inspect these extensions. String query parameters use form serialization. Repeated query/header values become arrays in Rustify and fail a declared string contract; array-valued parameter mappings are intentionally rejected rather than suggesting incompatible serialization. Literal header names in contracts must match the runtime's lowercase representation.

Strict mode rejects catch-all or escaped-brace paths, streaming input without media metadata, equivalent OpenAPI paths with different placeholder names, unsupported methods, older schema dialects, `$id`/anchors/dynamic references, external references, complex parameter-container constraints, non-string parameter properties, and reserved/duplicate/non-lowercase header mappings. Errors use `RUSTIFY_OPENAPI_001` with route context. Core schema errors keep their existing diagnostic code.

To deliberately omit unsupported routes:

```sh
cargo run -p rustify-cli -- openapi --manifest .rustify/manifest.json --allow-partial
```

Partial mode omits the entire affected operation and records each omission in `x-rustify-omitted-routes`, as well as the library's diagnostics array. It never returns a silent partial document. Invalid manifests or schemas still fail. Catch-all asset routes commonly need omission or a deliberately selected API-only manifest. The SSR example captures its API manifest before adding HTML/assets/documentation routes.

The export has `x-rustify-contracts-only: true`: it describes declared contracts, not every possible hook/handler response. Authentication, security schemes, servers, response headers, binary/SSE/WebSocket output types, and application authorization are not inferred. The generator follows [OpenAPI 3.1.1](https://spec.openapis.org/oas/v3.1.1.html); tests validate document structure against a vendored official schema and separately verify relocated JSON Schema behavior.

## Offline diagnostics

`rustify diagnose --manifest <file>` validates the same structures and reports actionable findings:

- `RUSTIFY_DIAG_001`: a route has no declared JSON response contract; media type/shape are unknown.
- `RUSTIFY_DIAG_002`: a legacy manifest does not declare enforced schemas.
- `RUSTIFY_OPENAPI_001`: a route cannot be represented under the supported export mappings.

Findings do not make a structurally valid manifest fail. The shared library uses `RUSTIFY_MANIFEST_001` for manifest structure failures. The CLI preserves `RUSTIFY_CLI_001` for these and command/JSON-input errors; core registration/schema codes remain unchanged. `valid: true` refers to offline validation only. These commands do not inspect live service health or certify authentication/security. Commands named `security` or `context` are not exposed.

## Static files

Open a root explicitly, then register a scoped catch-all:

```rust,ignore
use rustify::tooling::static_files::{StaticFiles, StaticOptions, static_files};
let files = StaticFiles::open("public", StaticOptions::default()).await?;
app.register_with(PluginOptions::new("assets").prefix("/assets"), |plugin| {
    static_files(plugin, files)
})?;
```

`StaticFiles::open` opens a directory capability before registration. Request-time reads use cap-std relative to that capability, protecting containment during path resolution rather than relying on a canonicalize-then-open comparison. Relative symlinks resolving within the root are supported; escapes are rejected. The root and its content are application-selected public assets. The adapter does not defend against an administrator intentionally publishing secrets through a file or in-root link. Directory handles close when the last owner drops.

`static_files` registers `GET /{*path}` within the plugin; HEAD uses Rustify's normal GET fallback and keeps the file length/validators while suppressing bytes. For custom routing, `files.respond(request, reply, path)` accepts a path already decoded exactly once, such as `request.param("path")`. Do not decode it again.

Empty/dot-prefixed path segments, traversal, backslashes, colons, percent characters after decoding, control characters, and paths over 4096 bytes are rejected. There is no directory listing, index-file lookup, SPA fallback, content compression, or range slicing. Missing/disallowed/non-regular files return 404; oversized files return 413. Unix file opens use nonblocking mode so FIFOs cannot hold a read worker indefinitely. The filename/root is not included in errors.

Defaults are 8 MiB per file, 16 concurrent reads, and `Cache-Control: no-cache`. Reads run on Tokio's blocking pool; a full adapter read limit rejects with 503. The permit remains with the blocking operation even if its request is cancelled. Reads buffer at most the configured limit plus one detection byte. Filesystem operations cannot be forcibly cancelled; slow/network filesystems may outlive request/server deadlines. This is a bounded buffered asset server, not a large-download streaming API.

Responses include a MIME type, `X-Content-Type-Options: nosniff`, a SHA-256 content ETag, and Last-Modified when the timestamp is representable as an HTTP date. Unknown extensions use `application/octet-stream`. Range requests receive the complete representation with `Accept-Ranges: none`. Configure `StaticOptions::cache_control` explicitly for long-lived versioned public assets or private content.

Conditional behavior includes strong `If-Match` and `If-Unmodified-Since` preconditions (412), weak `If-None-Match` matching (304), and `If-Modified-Since` (304). ETag preconditions take precedence over dates; a nonmatching If-None-Match does not fall through to If-Modified-Since. ETags hash the bytes actually read. Files modified in place during a read are not promised an atomic snapshot; publish assets with atomic replacement. Files are read/hashed even on HEAD and validator requests. Middleware that changes representation bytes must also update/remove validators.

## Project scaffolding

Crates remain unpublished, so scaffolding requires a local dependency path:

```sh
cargo run -p rustify-cli -- scaffold /tmp/my-rustify-app --name my-rustify-app --rustify-path "$PWD/crates/rustify-web"
cd /tmp/my-rustify-app
cargo test
cargo run
```

The new project contains an Edition 2024 Cargo manifest, a function-first `/health` endpoint, an injection test, a README, and `.gitignore`. It listens on `127.0.0.1:3000` by default; `RUSTIFY_LISTEN` overrides the address. `cargo run -- manifest.json` exports registrations without serving. It has no implicit database/authentication dependencies or plugin discovery. The local absolute dependency path must be updated when moving the project.

The target must not exist, including an empty directory or symlink, and its parent must exist. Package names and the dependency directory are validated before creation. File creation is exclusive; existing projects are never overwritten. A filesystem failure can leave a partial new project for inspection; the CLI does not recursively delete it. Scaffolding itself does not run Cargo, install dependencies, initialize Git, or execute generated code.

## Native SSR example

```sh
cargo run -p rustify-web --features tooling,templates --example ssr
curl 'http://127.0.0.1:3000/?name=Rustify'
curl http://127.0.0.1:3000/assets/style.css
curl http://127.0.0.1:3000/openapi.json
```

The [SSR example](../crates/rustify-web/examples/ssr.rs) combines the Phase 8 immutable MiniJinja service with `Reply::html`, a scoped static root, and an explicitly published API document. Query strings have a declared string/length contract. The page escapes its name, includes local CSS, and sets a restrictive Content-Security-Policy. Rendering remains native Rust; there is no JavaScript runtime, client hydration, framework wrapper, or frontend build pipeline. Template fuel/output limits and trust boundaries are documented in [ecosystem.md](ecosystem.md).

## Explicit MCP tools

```sh
cargo run -p rustify-web --features mcp --example mcp
```

This launches a local stdio MCP server, not an HTTP server. An MCP client should launch the binary as a subprocess; stdout is reserved for newline-delimited JSON-RPC. The [example](../crates/rustify-web/examples/mcp.rs) registers only `greet`, with an object input schema and an explicit authorization callback. The official SDK handles initialization, version negotiation, protocol dispatch, and cancellation. It suppresses responses to cancelled calls; the underlying handler future is dropped cooperatively. See the [MCP stdio transport specification](https://modelcontextprotocol.io/specification/2025-03-26/basic/transports).

`McpServer::new(principal, options, authorizer)` requires an application-selected principal and policy. The authorizer receives `Authorization { principal, tool, operation, arguments }`: `operation` is List or Call; listing has no arguments, calls include them. Listing filters tools through policy; execution rechecks policy with call arguments. Principal identity never comes from clientInfo or tool input. Stdio relies on the launching OS/application trust boundary, not OAuth or an HTTP token. Construct a separate service/principal for each independently authorized client.

`server.tool(name, description, input_schema, handler)` explicitly registers a tool. Input schemas must be offline-compilable object schemas; they are enforced before invocation. Duplicate/invalid names, more than 128 tools, descriptions over 4096 bytes, and oversized schemas are rejected. Default call/list limits are 16 concurrent operations, a 30-second cooperative deadline including policy, and 1 MiB serialized JSON arguments/result text. Unknown/denied tools and invalid arguments return protocol errors without executing handlers. Application errors, unwind panics, deadlines, and oversized results produce redacted `isError` tool results. Successful values are JSON serialized into MCP text content; no structured-output schema is advertised.

`serve_stdio()` waits for SDK transport completion. Advanced embedders can use the re-exported SDK's `ServiceExt` and cancellation handle with the same `ServerHandler`. Cancellation drops cooperative handler futures; it cannot undo effects or preempt blocking/CPU work. The SDK owns protocol tasks and wire parsing. Adapter byte limits apply after parsing and do not impose a wire-line/initialization memory limit; use this transport for trusted local clients. SDK debug/trace logging can include protocol payloads: keep the `rmcp` tracing target disabled when payloads are sensitive. The example installs no tracing subscriber and writes no application output to stdout.

No HTTP/SSE MCP transport, OAuth provider, prompts/resources/sampling, automatic REST-to-tool conversion, or security inference is bundled. Opting into MCP exposes only the explicitly supplied tool registry. Ordinary web and CLI inspection commands incur no MCP runtime dependency.

## Validation

Run the workspace checks in [CONTRIBUTING.md](../CONTRIBUTING.md). Tests cover OpenAPI structure against the official schema, local-reference semantics, strict/partial exports, CLI diagnostics and scaffold refusal to overwrite, static traversal/symlinks/special files/size bounds/conditional precedence/HTTP parity, and MCP initialization/listing/calls/authorization/schema rejection/errors/timeouts/cancellation over actual JSON-RPC streams. CI checks each feature independently and builds/tests a generated application. Runtime smoke checks exercise SSR/assets/OpenAPI, the MCP subprocess, and the scaffolded HTTP server.
