# Security plugins — Phase 4

Phase 4 provides optional scoped CORS, bearer authentication, authorization, cookies, sessions, and rate limiting. Enable `rustify-web`'s `security` feature and import `rustify_web::security::*` (or `rustify::security::*` when aliasing the package). The `rustify-security` crate can also be used directly with `rustify-core`. Core-only applications do not acquire cookie or cryptography dependencies.

These are application security building blocks, not a security audit, identity provider, or production certification. Phase 5 provides optional Rustls TLS; use HTTPS directly or terminate it at a trusted deployment boundary when using credentials. The independent `session-auth` feature adds cookie-session authentication and synchronizer-token CSRF validation; see [session authentication and PrimalJS](session-auth.md). JWT, OAuth, a password database, and a distributed storage adapter are not included.

## Registration and scope

Install helpers inside the plugin that owns the protected routes. They add hooks to that scope and its descendants, never its parent or siblings. Propagate installation errors with `?` so transactional plugin registration can roll back the entire configuration.

A typical registration order is:

1. `cors(plugin, config)?` to answer permitted preflights before authentication.
2. `rate_limit(plugin, policy, store, key)` for an admission limit before expensive work.
3. `cookies(plugin, signing_key)?`, then `sessions(plugin, config, store)?`.
4. `bearer_auth(plugin, verifier)` and `authorize::<Identity, _>(plugin, policy)`.
5. Routes and nested plugins.

Request hooks run ancestor-first, then in registration order. A parent authentication hook can reject a preflight before a child's CORS hook runs; install CORS at the shared ancestor in that case. A limiter placed after CORS does not count preflights that CORS already answered. For a per-principal limit, install the limiter after authentication and extract the principal in its key function.

Cookies, sessions, and CORS each support one installation per ancestry. Use sibling scopes for distinct configurations. Session cookie names should be distinct when applications share a host. Cookies with the same name at different paths are deliberately rejected as ambiguous input.

Security helpers do not synthesize manifest authentication claims. Manifest version 4 records the actual routes, scopes, hooks, and services; it does not certify that a route is protected.

## CORS

`CorsConfig` uses an exact HTTP(S) origin allowlist. Defaults allow no origins, allow GET/HEAD, deny additional request headers, disable credentials, and set preflight max-age to 600 seconds. Wildcard origins, methods, and headers are rejected. Origins must omit paths and trailing slashes; `null` origins are not supported. Matching is exact, without canonicalization.

Set `methods`, `allowed_headers`, `exposed_headers`, and `credentials` explicitly. Header names are `http::HeaderName` values and compare case-insensitively. Requests without Origin pass through. Disallowed or duplicate Origin values return 403. A permitted Origin receives CORS headers on normal responses and ordinary error responses; `Vary` is appended without deleting existing values, including on requests without Origin.

List route patterns in `preflight_paths`, relative to the plugin prefix. The helper registers explicit OPTIONS routes in the same scope. A valid OPTIONS request with Origin and Access-Control-Request-Method returns 204 without invoking authentication or the business handler. Unlisted paths retain normal 404/405 routing. An OPTIONS request without preflight headers is not implicitly accepted. The method allowlist describes CORS policy; it does not create business routes or verify that each allowed method has a handler at every path.

CORS is a browser response-access policy, not authentication or a CSRF defense. Configure authorization independently. Later application send hooks can change response headers; keep them consistent with the policy.

## Authentication and authorization

`bearer_auth` installs an OnRequest hook. Its async verifier receives an owned token and returns `Result<Option<Identity>>`. `Some(identity)` stores `Principal<Identity>` in request-local context; `None` returns 401 with `WWW-Authenticate: Bearer` and `Cache-Control: no-store`. Missing, duplicate, malformed, or non-Bearer Authorization headers are rejected before the verifier runs. Scheme matching is case-insensitive. Verifier errors propagate through normal scoped error handling; default 5xx responses redact internal diagnostics.

The application must validate the credential, expiration, revocation, and identity. Never treat merely decoding a token as validation. The framework does not store tokens or log them.

`authorize::<Identity, _>` runs a synchronous predicate at PreHandler. A missing principal returns 401; a denied policy returns 403. For asynchronous or resource-specific authorization, install a custom hook or perform checks in the handler. To authenticate from a session, explicitly validate its identity data and insert a principal in a hook; enabling sessions does not authenticate requests automatically.

Handlers access identity through:

```rust,ignore
let principal = request.context().extension::<Principal<MyIdentity>>()
    .ok_or_else(|| Error::internal("Authentication hook is missing"))?;
```

`Identity` must implement Clone + Send + Sync. A principal lives only in that request's context. Application-defined identity types should avoid exposing secrets through their own logging.

## Cookies

Install `cookies(plugin, Option<Key>)` before reading a jar with `Cookies::from_request(&request)`. `get` reads an unsigned value; `get_signed` verifies it and returns None for absent or invalid signatures. `set`, `set_signed`, and `remove` update a jar whose changes are appended as separate Set-Cookie headers during on_send, including ordinary error responses.

`CookieOptions` defaults are host-only, Path=/, Secure, HttpOnly, SameSite=Lax, and no Max-Age. Setting SameSite=None requires Secure. `__Secure-` and `__Host-` names enforce their Secure/path requirements. Removal must use the same path as creation and always emits an expiry cookie, even if no input cookie was present. Domain cookies are not exposed by this API.

Names, paths, and serialized output are validated; values use percent encoding. Each output cookie is limited to 4096 bytes. Input cookie headers are limited to 16 KiB and 128 unique names; malformed or duplicate names (including percent-encoded aliases) return 400. These limits also apply to injection requests.

Signing uses the `cookie` crate's signed jar. Supply a cryptographically random key of at least 64 bytes through `Key::try_from`, or use `Key::try_generate` and handle random-source failure. Persist keys securely across restarts if cookies must survive; this implementation has no fallback-key rotation ring. Signed values are authenticated, not encrypted. Do not store secrets in them.

## Sessions

Install `sessions` after cookies with a `SessionConfig` and `Arc<dyn SessionStore>`. Defaults are cookie name `rustify.sid`, Secure/HttpOnly/SameSite=Lax, a 30-minute absolute lifetime, and a 16 KiB serialized data limit. Session TTL must be a positive whole number of seconds. It controls server expiry and cookie Max-Age; ordinary reads/writes do not refresh expiry. Cookie HttpOnly is required.

`Session::from_request` returns a request-local snapshot. `get` reads a JSON value; `insert` and `remove` persist immediately. The first mutation creates a session and sets a cookie. Read-only anonymous requests allocate no persistent record. The cookie contains only a 256-bit random opaque identifier generated with the operating system random source; application data stays in the store. Unknown, malformed, or expired IDs are not adopted, and their cookies are expired. A subsequent mutation generates a new ID.

Call `regenerate().await?` after privilege changes. With `session-auth`, use `regenerate_with(data).await?` to replace the data and ID together after credential verification; it deletes the old ID before creating the new authenticated record. It invalidates the old ID before creating a replacement and preserves the snapshot data. Call `destroy().await?` on logout; it removes the server record, expires the cookie, clears local data, and prevents further writes through that handle. Stale handles cannot write or rotate a deleted/expired ID. After successful deletion, a later rotation failure cannot restore the old ID; obtain a fresh session through a new request. If backend deletion itself fails, rotation/logout returns an error and cannot guarantee server-side invalidation. Treat those errors as failures, not successful logout.

All session responses receive Cache-Control: no-store. Mutations are immediate, including if the handler later errors or times out. They are not rolled back by response-contract failures. A failed response may prevent the client from receiving a newly issued cookie, leaving a record until expiry. Do not retain request session/jar handles for background writes after response processing.

Concurrent requests use snapshots with last-writer-wins updates, not transactions or atomic counters. Invalidation prevents future storage updates and new requests from loading that ID; it cannot cancel already authorized in-flight work or erase a snapshot another request already loaded. Applications needing stronger guarantees must implement appropriate transactional authorization/storage operations.

`MemorySessionStore::new(capacity)` bounds record count and prunes expired records on access. It never evicts a live record to make room; capacity exhaustion returns 503. Storage is process-local, disappears on restart, and does not coordinate replicas. Pruning scans the bounded map; no throughput claim is made.

Custom `SessionStore` implementations must enforce absolute expiry and atomic create/update/delete operations. Create must never overwrite. Update must only modify an existing, unexpired ID and must preserve expiry. Delete returns whether a live ID was removed; this prevents stale rotation from resurrecting a session after logout. Remote stores must handle cancellation and ambiguous network failures conservatively. No external adapter is bundled.

## Rate limiting and peer identity

`RateLimit::new(requests, window)` validates a positive limit and window. `rate_limit` installs an OnRequest hook using an explicit key function and `Arc<dyn RateLimitStore>`. The built-in memory store uses fixed windows beginning at the first accepted request for a key. It admits at most the configured count per window; rejection returns 429, a rounded-up Retry-After in seconds, and Cache-Control: no-store. Rejected attempts do not extend the window. Fixed windows can admit a burst across adjacent boundaries.

Keys must contain 1–1024 bytes. `MemoryRateLimitStore::new(capacity)` bounds active key count, prunes expired windows on access, and returns 503 when full. Active keys are never evicted to admit a new identity. Counting is atomic within the process; restart resets counters. Use a separate store per policy or explicitly namespace keys when sharing storage. Custom stores must make the check-and-increment atomic and fail closed on backend errors.

`peer_ip` keys by `Request::peer_addr()`, the direct TCP peer supplied by the server. Forwarded and X-Forwarded-For headers never override it. Behind a reverse proxy this limits the proxy IP, unless the application supplies a carefully validated key function and trust policy. There is no automatic proxy trust configuration. Injection has no peer by default; use `.peer_addr(socket_address)` to simulate one, or supply another key function. Missing peers fail closed.

## Request-local hook state

`Request::context()` exposes the same local store used by send/error hooks. `insert_extension(value)` and `extension::<T>()` store and clone typed values; cloneable handles can share mutable state across stages. Values are not printed by HookContext's Debug implementation. This store is independent of `Request::extensions()`, which remains owned HTTP request metadata and includes transport information internally. Neither store is an authorization boundary against application code.

## Runnable example and validation

Run the loopback-only example with a token you supply:

```sh
RUSTIFY_DEMO_TOKEN='replace-with-your-own-long-random-token' cargo run -p rustify-web --features security --example security
```

It exposes `/health`, protected `POST /api/visits`, and `POST /api/logout`. Send Authorization: Bearer with the configured token and preserve cookies between requests. `/api/visits` persists a visit count; it is an illustration of session storage, not a concurrent counter. The example compares a configured token directly for demonstration and explicitly disables Secure cookies for loopback HTTP. Production should use a real verifier and HTTPS with the default Secure cookie setting.

Tests cover preflight policy, scope isolation, authentication rejection, authorization, signed-cookie tampering, cookie ambiguity/attributes, session fixation/rotation/invalidation/expiry, stale writers, storage limits/failures, concurrent rate limiting, and actual TCP peer/CORS/cookie behavior. Run workspace tests with `--all-features` to compile the public example too. These tests do not constitute a security audit.

## References

The CORS implementation follows the relevant response/header rules in the [Fetch CORS protocol](https://fetch.spec.whatwg.org/#http-cors-protocol). Cookie parsing/signing uses the [cookie crate](https://docs.rs/cookie/0.18.3/cookie/) and its [key API](https://docs.rs/cookie/0.18.3/cookie/struct.Key.html). Session IDs use [getrandom](https://docs.rs/getrandom/0.3.4/getrandom/fn.fill.html); lifecycle and cookie defaults were informed by [OWASP session management guidance](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html).

Security hooks run before streaming input is handed to a handler and before WebSocket upgrade callbacks begin. WebSockets require their own explicit Origin policy; CORS is not a WebSocket authentication mechanism. See [transport.md](transport.md).
