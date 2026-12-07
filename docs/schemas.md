# Schema validation and response contracts

Phase 3 makes route schemas executable contracts. They are compiled once during registration and shared across requests. Request validation runs between PreValidation and PreHandler; response validation covers serialization and the final output of response hooks. HTTP requests and injection use the same implementation.

## Declare a contract

```rust
use rustify_web::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateUser {
    #[schemars(length(min = 1, max = 100))]
    name: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct User {
    id: u64,
    name: String,
}

async fn create_user(request: Request, reply: Reply) -> Result<Response> {
    let input: CreateUser = request.json()?;
    reply.status(StatusCode::CREATED).json(User { id: 1, name: input.name })
}

fn application() -> Result<Rustify> {
    let mut app = Rustify::new();
    app.route(
        Route::new(Method::POST, "/users", create_user)
            .body::<CreateUser>()
            .response_for::<User>(StatusCode::CREATED)
    )?;
    Ok(app)
}
```

Depend on `serde` with `derive` and `schemars = "1"` to derive schemas. The runnable `users` example demonstrates this API with an inherited counter service. It still does not persist records.

Typed builders generate schemas; raw builders accept a `serde_json::Value` for contracts authored directly:

| Input | Typed builder | Raw builder |
| --- | --- | --- |
| JSON body | `.body::<T>()` | `.body_schema(json!(...))` |
| Path parameters | `.params::<T>()` | `.params_schema(json!(...))` |
| Query parameters | `.query::<T>()` | `.query_schema(json!(...))` |
| Request headers | `.headers::<T>()` | `.headers_schema(json!(...))` |
| Default success response | `.response::<T>()` | `.response_schema(json!(...))` |
| Exact status response | `.response_for::<T>(StatusCode::CREATED)` | `.response_schema_for(StatusCode::CREATED, json!(...))` |

Each setter replaces the previous declaration for that location/status. There are no inherited implicit schemas; each route owns its contracts. Plugin services and hooks remain inherited independently.

A raw body schema can add constraints without changing a Rust model:

```rust
let schema = json!({
    "type": "object",
    "required": ["name"],
    "additionalProperties": false,
    "properties": { "name": { "type": "string", "minLength": 2 } }
});
```

Invalid schemas, unresolved references, or unsupported response status declarations fail `app.route(...)` before insertion. Errors inside a plugin roll back its entire registration transaction. `validate_schema(&value)` is also available for standalone schema compilation checks.

## Request behavior

OnRequest and PreParsing run before body collection. PreValidation runs with bounded bytes and can inspect headers or short-circuit. The framework then validates params, query, headers, and body in that order, before invoking PreHandler or the route handler. Validation stops at the first failure. Early hook responses intentionally skip later request validation; their declared response contract still applies.

A declared body schema requires JSON (`application/json` or `application/*+json`, including media-type parameters). Missing/incompatible media types return 415. Malformed or empty JSON returns 400. A valid JSON value that violates a schema returns 400 with `RUSTIFY_VALIDATION_001`. Boolean `false` schemas reject all values; boolean `true` body schemas still require syntactically valid JSON and a JSON media type. No declaration means no automatic validation for that location.

After body validation, `request.validated_body()` returns the validated `serde_json::Value` without another parse. It is None before validation or on routes without body schemas. `request.json::<T>()` remains available for typed deserialization; it independently deserializes the original bytes, so custom Serde rules may still reject input accepted by a schema. Business rules such as database uniqueness remain the application's responsibility.

Validation uses these representations:

- **Params:** object mapping names to decoded UTF-8 strings.
- **Query:** object mapping each name to a decoded string, or an array of strings when the name repeats. A single occurrence stays a string. There is no bracket/nested-object parsing.
- **Headers:** object with lowercase names, string values, and arrays for repeated header fields. Header values that cannot be represented as text are rejected when a header schema is declared. Header names inside the schema must use lowercase, for example `#[serde(rename = "x-api-key")]`.
- **Body:** the parsed JSON value, with its native JSON types.

There is no type coercion, default insertion, or removal of additional properties. For example `?page=2` has string value `"2"`, not integer 2. Use string patterns for path/query numbers and parse them in the handler. Avoid `additionalProperties: false` on header schemas unless you intentionally enumerate every ordinary HTTP header. Injection does not synthesize the network parser's Host or framing headers; supply any such headers required by your contract.

PreHandler can still mutate headers or request-local state after validation. Those are trusted application hooks; the framework does not promise to revalidate every mutation. The body and route parameters have no mutable public setters.

## Response contracts and serialization

`.response::<T>()` is the default contract for 2xx responses that carry a body. An exact status declaration wins over this default, and can also cover redirects and client/server error responses. No exact match plus no applicable default means no contract for that status. Declare every status whose output you need constrained; a success schema alone does not constrain a 404.

The handler receives a Reply associated with its route's compiled contracts. For a selected contract, `reply.json(value)` converts the Serde value to JSON, validates it, and only then serializes bytes. With no selected response schema, the original direct Serde byte serializer remains in use. This is schema-checked serialization, not generated machine code or a performance claim.

The final dispatcher checks the serialized response again after all on_send hooks. This catches responses built manually, use of `Reply::new()` inside a handler, and hook mutations of bytes, content type, or status. Selected response contracts require a JSON content type and valid JSON bytes. Incorrect output produces a generic 500; raw rejected payloads are not returned to the client. A bodyless 204, 205, or 304 skips JSON contracts and retains normal HTTP suppression rules. Explicit schemas for those statuses or informational statuses are rejected during registration. HEAD validates the unsuppressed representation, then suppresses its bytes.

Schema enforcement does not silently project or strip fields. Use `additionalProperties: false` (or `#[serde(deny_unknown_fields)]` when generating a schema) to reject unexpected object properties. If a schema permits extra properties, they are serialized. Serde field attributes and explicitly chosen response types still control ordinary output serialization.

Schema errors follow scoped observers/renderers. Newly rendered error responses are checked against their applicable status contract too. If an error response or its on_send chain fails, the framework returns its generic internal-error response without retrying that chain or invoking an endlessly failing renderer. This terminal fallback deliberately bypasses route response contracts, including an impossible explicit 500 contract, to avoid recursion and leaking invalid output.

## Diagnostics and disclosure

| Code | Behavior |
| --- | --- |
| `RUSTIFY_SCHEMA_001` | Registration/CLI compilation error; includes declaration location and route context where available |
| `RUSTIFY_VALIDATION_001` | 400 request contract failure; includes body/params/query/headers location internally |
| `RUSTIFY_RESPONSE_001` | 500 response contract failure; default HTTP renderer uses a generic internal-error body |
| `RUSTIFY_JSON_001` / `RUSTIFY_JSON_002` | Existing 415 media-type / 400 JSON parsing failures |

Validation diagnostics include the failing schema keyword path where available. They omit instance values, submitted object keys, and the validator's raw display message. Default HTTP responses expose only safe code/message text, and logging still omits diagnostic context. Custom hooks/renderers own any additional disclosure they introduce.

## Offline compilation and limits

Rustify uses the [jsonschema 0.33 validator](https://docs.rs/jsonschema/0.33.0/jsonschema/) with file/HTTP resolution features disabled and a rejecting external retriever. Local `$ref`, `$defs`, and references to embedded resources are supported. Standard draft meta-schemas are supplied by the validator. External schemas must be embedded rather than fetched during startup. Known format checks are enabled; unknown formats remain annotations, which accommodates generated Rust-specific formats such as `uint64`. JSON Schema defaults remain annotations.

Schema compilation and validation are synchronous. Treat schema definitions as trusted application configuration. Complex patterns and deeply nested data can consume CPU or additional memory, and Tokio's cooperative request timeout cannot preempt synchronous validation. The body limit bounds incoming bytes, not JSON-tree or validator allocations. Requests with body schemas retain both bounded bytes and a parsed JSON value for the handler. No claim of auditing, schema-engine completeness beyond the dependency, or benchmark superiority is made.

## Injection and inspection

```rust
let response = app.inject().post("/users").json(json!({"name":"Lem"})).send().await?;
assert_eq!(response.status(), StatusCode::CREATED);
let body: serde_json::Value = response.json()?;
assert_eq!(body["name"], "Lem");
```

`ResponseExt`, exported by the prelude, supplies fallible `json::<T>()` and UTF-8 `text()` helpers for buffered responses. Validation failures are HTTP responses, not injection configuration errors. Injected bodies and network bodies share the same validators, hook order, and response-contract checks; real-socket tests cover that parity separately from HTTP parsing.

Manifest version 3 adds params/query/header schemas and exact-status response schemas, and marks the transition from descriptive to enforced contracts. The CLI reads versions 1–4; schema output includes `runtime_enforced` according to the exporting version. The CLI compiles declared schemas offline, including in legacy manifests, but does not run application handlers or verify service availability. Invalid legacy schema declarations may now fail inspection instead of passing a shape-only check.

## Streaming boundary

Phase 5 streaming input cannot declare a buffered JSON body schema; registration rejects the combination. Path/query/header validation still applies. An applicable JSON response contract rejects streamed output before headers are returned, including streams introduced by send hooks. This preserves enforcement without unbounded collection. See [transport.md](transport.md).
