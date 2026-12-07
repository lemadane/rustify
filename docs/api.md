# API guide

## Registration and routing

Use `Rustify::new()` or fallible `Rustify::with_config(Config { .. })`. Register handlers before calling `listen` or `serve`, which consume the application. `get`, `post`, `put`, `patch`, `delete`, `head`, and `options` accept ordinary async functions or closures returning `Result<Response>`.

`Route::new(Method::POST, "/users", create_user)` provides explicit registration metadata. Chain `name`, `description`, `body::<Input>()`, and `response::<Output>()`, then pass the route to `app.route(...)`. Functions infer request/reply types; closures passed directly to `Route::new` may need `Request` and `Reply` annotations. A struct may implement the public `Handler` trait for controller-style composition.

Matchit patterns use `/users/{id}` and `/files/{*rest}`. Static matches take precedence over parameter matches within a method. Matching is case-sensitive and trailing slashes are significant; there are no implicit redirects. Parameter bytes are percent-decoded once and must be UTF-8. Query decoding uses form conventions (`+` means space); malformed query encoding uses the underlying decoder's replacement behavior. Paths are not normalized for filesystem access.

Each method has its own route tree. Duplicate or conflicting patterns within a method fail during registration with `RUSTIFY_ROUTE_002`. Failed registration does not append metadata. Registration records the Rust caller's source file, line, column, and handler type name. Type names and closure names are compiler descriptions, not guaranteed stable identifiers; use `.name("create_user")` for a deliberate name.

An unmatched path returns 404. A known path without a matching method returns 405 with `Allow`. HEAD falls back to GET when no HEAD match exists, preserves the representation length, and sends no body. Explicit HEAD routes take precedence. OPTIONS is explicit: there is no automatic CORS or OPTIONS responder. Unsupported registration methods, including CONNECT, are rejected. Different methods can use different parameter names and patterns.

## Request and services

`Request` owns its HTTP parts, bounded `Bytes` body, decoded path parameters, and shared service registry. Access it through:

| Method | Result |
| --- | --- |
| `method()`, `uri()`, `headers()` | Borrowed HTTP metadata |
| `body()` | Buffered byte body |
| `param("id")` | Fallible borrowed decoded parameter |
| `query("filter")` | First matching decoded value |
| `query_pairs()` | All decoded pairs, preserving repetition/order |
| `json::<T>()` | Typed Serde deserialization |
| `state::<T>()` | Optional borrowed registered service |

`json` requires `application/json` or an `application/*+json` media type (parameters such as charset are accepted). Missing or incompatible media types return 415; invalid JSON or incompatible fields return 400. Without a body schema, deserialization is opt-in inside the handler. With a body schema, JSON is parsed and validated before PreHandler; `validated_body()` exposes that parsed value. Serde's normal unknown-field behavior applies; use `#[serde(deny_unknown_fields)]` when appropriate.

`app.decorate(service)` registers a cloneable, `Send + Sync + 'static` service by concrete type. Registering the same type replaces it. Use newtype wrappers for two services with the same underlying type and `Arc<T>` for shared resources. Root services are inherited by plugin scopes; child decorations shadow parent values without leaking to siblings. Mutable services need their own synchronization. Use `request.extensions_mut()` for request-local values. See [plugins and lifecycle hooks](plugins.md).

## Responses and errors

`Reply::new()` defaults to 200. Chain `status(StatusCode::CREATED)` and fallible `header("name", "value")?`, then finish with `json`, `text`, `html`, or `bytes`. Header calls append values, allowing repeated Set-Cookie headers. A supplied Content-Type overrides the serializer's default. HTML is sent verbatim, without escaping. `Response` is `http::Response<Bytes>` and supports normal HTTP inspection and custom construction.

The dispatcher owns framing, recalculates Content-Length, and removes Transfer-Encoding. It suppresses bodies for HEAD, 204, 205, and 304. For 204/304, Content-Length is omitted; 205 receives zero length. Informational final responses are rejected except for validated WebSocket upgrades with the optional websocket feature. Streamed output omits Content-Length; see [transport.md](transport.md).

`Error` contains an HTTP status and a serializable `Diagnostic` with a stable code, severity, message, suggestion, and optional context. Use `Error::bad_request`, `Error::internal`, or `Error::new` for application errors. Default HTTP error bodies expose only code/message; server errors use a generic 500-series body. Full diagnostics are available programmatically, not automatically printed. Framework logs omit error messages to avoid leaking values. Custom handlers and diagnostics may contain application-provided information and need their own disclosure policy.

`app.set_error_handler(|error| -> Response { ... })` replaces root error rendering. Plugins can override it for their own subtrees. Keep this synchronous callback short. Request-processing panics are caught under unwind builds; abort builds cannot recover. The normal Rust panic hook still runs and can print application data. A panicking error callback falls back to a generic internal response. Client protocol/header errors detected by Hyper occur before this callback.

| Code | Meaning |
| --- | --- |
| `RUSTIFY_ROUTE_001` | Invalid route path |
| `RUSTIFY_ROUTE_002` | Duplicate/conflicting route pattern |
| `RUSTIFY_ROUTE_003` | Unsupported registration method |
| `RUSTIFY_CONFIG_001` | Invalid resource limits |
| `RUSTIFY_REQUEST_001` | Malformed request/injection/path parameter |
| `RUSTIFY_JSON_001` | Unsupported JSON media type |
| `RUSTIFY_JSON_002` | Invalid/incompatible JSON body |
| `RUSTIFY_BODY_001` | Body limit exceeded |
| `RUSTIFY_TIMEOUT_001` | Request deadline exceeded |
| `RUSTIFY_NOT_FOUND_001` | No path match |
| `RUSTIFY_METHOD_001` | Method mismatch |
| `RUSTIFY_INTERNAL_001` | Internal, I/O, serialization, or panic failure |
| `RUSTIFY_PLUGIN_001` | Plugin name, prefix, dependency, or registration panic |
| `RUSTIFY_STATE_001` | Required service missing from scope ancestry |
| `RUSTIFY_HOOK_001` | Close hook total deadline exceeded |
| `RUSTIFY_SCHEMA_001` | Invalid/unresolved schema at registration |
| `RUSTIFY_VALIDATION_001` | Request contract failure |
| `RUSTIFY_RESPONSE_001` | Response contract failure |
| `RUSTIFY_CLI_001` | CLI input or manifest failure |

## Manifests and CLI

`manifest()` returns serializable `Manifest` version 4; `export_manifest(path)` writes it as pretty JSON. The parent directory must exist. Export overwrites the target file and should happen during startup/build tooling. Regenerate after registration changes; an old exported file is only a snapshot. Source paths may reveal build directory names: keep manifests private unless reviewed.

The CLI reads files only. `inspect` returns the manifest, `routes` returns registrations, `schema` returns body, params, query, header, and response schemas, and `plugins` and `dependencies` inspect registered scopes and their declarations. `validate` checks supported version, scope/dependency structure, required services, route syntax/conflicts, and schema compilation using the offline runtime compiler. Versions 1–4 remain readable; plugin inspection requires version 2 or later. It does not start the app, examine source, or test service availability. Legacy manifests with invalid schemas can now fail compilation checks. All commands accept `--manifest <path>` and `--json`; errors are JSON on stderr with nonzero exit. Without `--json`, output is pretty JSON. Unsupported commands fail rather than simulating results.

To add schemas, depend on `serde` with `derive` and `schemars = "1"`, then derive `Deserialize, JsonSchema` for inputs and `Serialize, JsonSchema` for outputs. Schema generation happens at route registration. Declared schemas compile during registration and constrain input and output at runtime. Raw schema setters and exact-status response contracts are also available; see [the schema guide](schemas.md). No security/authentication fields are inferred.

## Security and request context

Enable the public crate's `security` feature for [Phase 4 security plugins](security.md). `Request::context()` shares typed request-local values with send/error hooks via `insert_extension` and `extension`; HTTP `extensions()` remain separate. `Request::peer_addr()` returns the direct TCP peer, never an address inferred from forwarded headers. Injection can set a simulated peer with `.peer_addr(address)`.

## Streaming and protocols

See [Phase 5 transport APIs](transport.md) for Route::stream_body, Reply::stream/sse, injection collection, optional TLS/HTTP2/WebSocket/multipart support, and on_transport observations. Buffered Response remains an HTTP response of Bytes; streamed payloads use a single-consumption extension exposed through ResponseExt. Manifest version 4 records streaming input and transport observer counts.

### Route registration limits

Route paths and plugin prefixes reject whitespace and control characters. Routes accept at most 25 ordinary named parameters; catch-all parameters are separate. Excess parameters return `RUSTIFY_ROUTE_001` before reaching Matchit, which otherwise panics at this boundary. Doubled literal braces do not consume parameter slots.
