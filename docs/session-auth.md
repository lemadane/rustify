# Optional session authentication and PrimalJS integration

Enable `features = ["session-auth"]` on `rustify-web` and import
`rustify_web::session_auth`. The feature enables the existing `security`
building blocks and the independently gated `rustify-security/session-auth`
module. The default HTTP build and `security` alone do not install or expose
this module. No JavaScript runtime, frontend dependency, ORM, JWT, or identity
provider is required.

## PrimalJS review

Reviewed PrimalJS commit
[`75e7d2e9b4957548b52a5f7d241cff39bea6912c`](https://github.com/lemadane/primaljs/tree/75e7d2e9b4957548b52a5f7d241cff39bea6912c),
including [the auth implementation](https://github.com/lemadane/primaljs/blob/75e7d2e9b4957548b52a5f7d241cff39bea6912c/src/auth/index.js),
[its documented contract](https://github.com/lemadane/primaljs/blob/75e7d2e9b4957548b52a5f7d241cff39bea6912c/docs/AUTH.md),
and [its development server](https://github.com/lemadane/primaljs/blob/75e7d2e9b4957548b52a5f7d241cff39bea6912c/examples/auth-app/server.js).

The relevant findings and backend decisions are:

| PrimalJS behavior | Rustify counterpart |
| --- | --- |
| Browser-managed cookie sessions; no password/token verification in the frontend | Application verifier plus opaque server-side sessions |
| CSRF retrieval before every unsafe operation, including login/logout | Anonymous pre-session and a session-bound synchronizer token |
| Default four-endpoint JSON contract; redirects rejected | Explicit `auth_routes` registration with direct JSON/204 responses |
| Public profile allowlist and presentation-only role helpers | Typed public profile plus backend `authorize` policies |
| 401 clears frontend state; 403 preserves it and clears cached CSRF | 401 for unauthenticated reads, 403 for authorization/CSRF/origin rejection |
| No automatic write retries; cancellation cannot guarantee server rollback | Immediate session mutations, invalidation before replacement, honest failure responses |
| Singleton browser state; cross-tab notifications trigger revalidation | Per-request identities and current-user lookup, never a shared frontend singleton on the server |

The PrimalJS example server is explicitly a development fixture: its fixed
credentials and unbounded in-memory map are not a production identity service.
Rustify uses the existing bounded session-store interface and application-owned
credential verification instead. This review establishes the integration
contract, not a security audit or certification of either project.

## Explicit installation

Install cookies and sessions first, then the authentication hooks. Register
login endpoints in their own child scope, and authorization in protected sibling
scopes. The helpers do not automatically protect every route or expose endpoints.

```rust,no_run
use rustify_web::{prelude::*, security::*, session_auth::*};
use std::{sync::Arc, future::Future};

fn configure<V, VF, L, LF>(app: &mut Rustify, verify: V, lookup: L) -> Result<()>
where
    V: Fn(LoginCredentials) -> VF + Send + Sync + 'static,
    VF: Future<Output = Result<Option<String>>> + Send + 'static,
    L: Fn(String) -> LF + Send + Sync + 'static,
    LF: Future<Output = Result<Option<AuthUser>>> + Send + 'static,
{
    app.register_with(PluginOptions::new("api").prefix("/api"), |api| {
        cookies(api, None)?;
        sessions(api, SessionConfig {
            cookie_name: "__Host-Session".into(),
            ..SessionConfig::default()
        }, Arc::new(MemorySessionStore::new(10_000)?))?;
        session_auth(api, SessionAuthConfig::new("https://app.example.com"), verify, lookup)?;
        api.register_with(PluginOptions::new("auth").prefix("/auth"), auth_routes)?;
        api.register_with(PluginOptions::new("protected"), |private| {
            require_auth(private)?;
            private.get("/orders", async |_, reply| reply.json(json!([])))?;
            private.register_with(PluginOptions::new("admin"), |admin| {
                authorize::<AuthUser, _>(admin, |user| user.has_role("ADMIN"));
                admin.get("/admin", async |_, reply| reply.json(json!({"allowed": true})))?;
                Ok(())
            })?;
            Ok(())
        })?;
        Ok(())
    })?;
    Ok(())
}
```

`verify` receives owned `LoginCredentials { username, password }` and returns a
stable subject ID or `None` for invalid credentials. The type deliberately has
no Debug or Serialize implementation. Verify password hashes using a suitable
password-hashing library; never trust an ID or role supplied by the browser.
Return `Err` for backend failure, not invalid credentials. Verifier and lookup
errors are mapped to a generic 503 without retaining their source text.

`lookup` receives the subject and returns its **current** `AuthUser`, or `None`
for an account that may no longer authenticate. It runs after successful login
verification and on every subsequent request carrying that subject in this
scope. Its returned ID must match. This avoids indefinitely trusting roles
captured at login, but does not cancel operations already authorized in flight.
Role names are case-sensitive; resource-specific authorization remains the
application's responsibility. Handlers can read `Principal<AuthUser>` from
`request.context()`.

`AuthUser` permits only string `id`, optional string `username`, `name`, `email`,
`avatarUrl`, and string `roles`. No arbitrary account object is serialized.
IDs are nonempty and at most 256 bytes; optional fields are at most 2,048 bytes;
roles are at most 64 entries of 1–128 bytes; the serialized profile is at most
8 KiB. Applications must still choose public values for these fields.

The public handlers `csrf`, `login`, `session`, and `logout` can be registered at
custom paths. Their HTTP methods are enforced. They require the installed hooks;
registering a handler alone fails closed. Route conflicts should propagate with
`?` from `register_with`, which rolls back the complete plugin transaction.
Duplicate authentication installation in an ancestry is rejected. Sibling scopes
can use independent cookies, stores, and callbacks. Use separate store instances
or properly namespaced adapters for distinct authentication realms.

## HTTP contract

| Endpoint under the example prefix | Result |
| --- | --- |
| `GET /api/auth/csrf` | 200 `{ "csrfToken": "..." }`; creates an anonymous session only if needed |
| `POST /api/auth/login` | JSON credentials; 200 `{ "authenticated": true, "user": { ... } }` and a new cookie |
| `GET /api/auth/session` | 200 session response or 401 for no valid identity |
| `POST /api/auth/logout` | 204 only after server-side deletion succeeds; expires the cookie |

Login accepts only `application/json` (optional MIME parameters), with exactly
`username` and `password` string fields. Empty credentials, usernames above 256
bytes, or passwords above 4,096 bytes receive 400. Its additional body limit
defaults to 8 KiB; the core's configured body limit applies during collection.
Unexpected fields, including submitted roles, are rejected. Invalid credentials
receive a generic 401. Failed credential verification leaves the existing server
session unchanged; a frontend may nevertheless clear its local state on 401.

All session-scope responses receive `Cache-Control: no-store` through the
existing sessions plugin, including ordinary errors. Authentication responses
contain no session identifier or password. IDs are carried only in cookies;
CSRF tokens are intentionally returned separately and never in the public user.

## CSRF and origins

The implementation uses the stateful synchronizer-token approach described in
[OWASP's CSRF guidance](https://cheatsheetseries.owasp.org/cheatsheets/Cross-Site_Request_Forgery_Prevention_Cheat_Sheet.html).
A 256-bit random token is stored in the session and returned by `/csrf`.
Every method except GET, HEAD, and OPTIONS requires a single matching token in
`X-CSRF-Token`, checked in constant time. Login and logout are included. Tokens
are stable within a session, so separate tabs can retrieve the same current
token. Both the session ID and token change on successful login.

Configure exact HTTP(S) origins without trailing slash, credentials, or paths.
An Origin header, when present, must match the allowlist. Unsafe requests require
one by default; duplicate, `null`, or disallowed values are rejected. Host,
Forwarded, and X-Forwarded-* headers never establish trust. Set `require_origin =
false` explicitly only to admit origin-less clients; CSRF validation still runs.
The CSRF header is configurable but must begin `x-` and cannot begin
`x-forwarded-`. Tokens in query strings or request bodies are never accepted.

A CSRF rejection returns 403, including an unsafe request carrying an expired
session cookie. PrimalJS clears its cached token after 403; explicit restoration
or a subsequent user-initiated request can obtain fresh state. The backend does
not silently replay a failed write. Reading `/session` with an expired cookie
returns 401. Keep all business mutations on unsafe methods.

For cross-origin deployments, install the existing `cors` helper **before**
sessions/authentication, with explicit frontend origins, credentials, GET/POST
and other used methods, `content-type`, your CSRF header, and explicit preflight
paths. Configure compatible cookie attributes, and use HTTPS. Origin validation
does not emit CORS headers; these are separate policies. SameSite alone is not
the CSRF defense. Neither mechanism prevents same-origin XSS.

## Sessions, storage, and lifecycle

Registration performs no I/O and starts no tasks. The module reuses
`SessionStore`, `SessionConfig`, `MemorySessionStore`, and the cookie integration;
see [the security guide](security.md) for their contracts. The default session
TTL is an absolute 30 minutes. Cookie defaults are Secure, HttpOnly, host-only,
Path=/, SameSite=Lax. For the `__Host-Session` name, retain Secure and Path=/.

Anonymous `/csrf` calls consume bounded session capacity. Install an admission
rate limit before sessions, using the actual TCP peer or an explicitly validated
application identity. Memory stores fail closed at capacity, are process-local,
and disappear on restart. No durable/distributed session adapter is bundled.
Applications provide one through `SessionStore` when needed. Do not infer trusted
proxy identity from forwarded headers.

Successful login uses `Session::regenerate_with` to delete the old ID before
creating a fresh record containing only the subject and new CSRF token. It
intentionally discards pre-login session data. Authentication data is never
written into the old record. If replacement fails after deletion, the old ID
stays invalid. Concurrent login from an already deleted ID fails. Logout storage
failure returns 503; it never reports successful server invalidation.

Mutations are immediate and are not rolled back if response transmission,
serialization, later hooks, or the request deadline fail. Cancellation can leave
an accepted operation's outcome unknown. Invalidation cannot cancel an already
loaded request snapshot. Do not retain session handles for background mutation.
The auth module owns the `rustify.auth.subject` and `rustify.auth.csrf` session
keys; application code must not edit them or rotate IDs while retaining their
old authentication state. Use separate stores for independent session realms.

## Frontend configuration

With the default route prefix, PrimalJS requires no response adapters:

```js
import { Auth } from '@lemadane/primaljs/auth';
Auth.configure();
await Auth.restore();
await Auth.login({ username, password });
const response = await Auth.fetch('/api/orders');
await Auth.logout();
```

For a trusted API origin, explicitly configure its four endpoint URLs,
`trustedOrigins`, and `credentials: 'include'` in PrimalJS. Serve the frontend
under the configured origin. Keep authentication and sensitive API paths out of
service-worker caches and offline fallbacks. Frontend routing and role controls
are presentation behavior; backend authorization must remain installed.

## Example, diagnostics, and validation

[The runnable example](../crates/rustify-web/examples/session_auth.rs) uses one
operator-configured account, an Argon2id PHC password hash, two bounded password
verification workers, a direct-peer rate limit, and a bounded memory session
store. Supply `RUSTIFY_AUTH_USERNAME` and `RUSTIFY_AUTH_PASSWORD_HASH`, then run:

```sh
cargo run -p rustify-web --example session_auth --features session-auth
```

It listens at `http://127.0.0.1:3000` and permits that browser origin. Its Secure
cookie flag is disabled explicitly for loopback development. The account has
role `USER`; `/api/admin` consequently returns 403. Password storage/provisioning,
registration, password reset, MFA, OAuth, and account persistence are outside this
module. Argon2 is an example-only development dependency, not a runtime dependency
of this auth integration.

| Diagnostic | Meaning |
| --- | --- |
| `RUSTIFY_SESSION_AUTH_001` | Missing prerequisite, duplicate installation, or invalid configuration |
| `RUSTIFY_SESSION_AUTH_002` | Login/session authentication required (401) |
| `RUSTIFY_SESSION_AUTH_003` | CSRF/origin/header rejection (403) |
| `RUSTIFY_SESSION_AUTH_004` | Login body/media-type/size or handler-method rejection (400/415/413/405) |
| `RUSTIFY_SESSION_AUTH_005` | Verifier, lookup, randomness, profile, or mutation failure (503) |

Protected-scope authorization also uses existing `RUSTIFY_AUTH_001` (401) and
`RUSTIFY_AUTH_002` (403). Cookie/session-load errors use the existing security
codes. No auth claims are fabricated in the manifest; it reports actual routes,
scopes, hooks, and services.

Tests exercise contract responses, cookie flags, CSRF/origin checks, preflights,
current roles, disabled accounts, expiry, capacity, transaction rollback,
mutation failures, a login/logout race, and real HTTP on ephemeral loopback
sockets. They do not constitute a browser-level deployment or security audit.
