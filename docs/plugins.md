# Plugins, services, and lifecycle hooks

Phase 2 adds synchronous, transactional plugin registration and async lifecycle callbacks. Ordinary functions remain the main API:

```rust
use rustify_web::prelude::*;

fn user_routes(plugin: &mut Plugin<'_>) -> Result<()> {
    plugin.get("/users", async |_, reply| reply.json(json!([])))?;
    Ok(())
}

fn application() -> Result<Rustify> {
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("users").prefix("/api"), user_routes)?;
    Ok(app)
}
```

This registers GET `/api/users`. `register(user_routes)` derives a name from the Rust function type. Prefer `register_with` with an explicit name for closures, multiple instances, or stable inspection output. Duplicate sibling names are errors. Names may repeat in separate parents.

## Scopes and registration

Every plugin gets a child scope. `Plugin` exposes routes, nested registration, services, hooks, and its error renderer, but not root configuration or server startup. Prefixes compose; a trailing slash on a plugin prefix is trimmed. A route `/` under `/api` is `/api/`, not `/api`. Prefixes must be static absolute paths; parameter patterns belong in route paths.

Children resolve services and hooks from their full ancestor chain. A child's `decorate` shadows the same type in its ancestors, without changing the parent or siblings. Registering the same type in one scope replaces that local value. Hooks run ancestor-first, then registration order within each stage. All routes in a scope use its final configuration: services and hooks added after a child or route registration still apply to it. There is no per-route registration-order snapshot.

Registry isolation is not deep object isolation. An inherited `Arc<Mutex<T>>` intentionally refers to the same shared service. Use a child decoration to substitute an independent instance. Request-local data belongs in `request.extensions_mut()`, not in shared services.

Registration is synchronous so errors are returned immediately. Each registration is a transaction covering the child, descendants, route trees, services, hooks, and metadata. A failure or unwind panic restores the previous graph. A parent can catch a nested registration error and continue; if the parent subsequently fails, its entire subtree is removed. Unwind recovery does not work in panic-abort builds. External effects performed by plugin code—files, shared mutable objects, spawned work—cannot be rolled back. Do async resource initialization before registration or in an application hook using an explicitly shared service.

`PluginOptions::depends_on("name")` requires an already registered visible plugin: an ancestor or a child of an ancestor. Dependencies must be registered before dependents. A sibling dependency does **not** grant access to that sibling's private services or hooks. Put intentionally shared services in a common ancestor. Dependencies are checked at registration, so forward references and cycles fail.

`plugin.require::<Service>()` records a typed requirement. `app.validate()` resolves it against the final scope graph. `serve` and injection call validation automatically; unmet requirements fail before handling requests. Late parent decorations are allowed. Requirements report `RUSTIFY_STATE_001` with the service type and scope name. The same concrete type must be used by `decorate`, `require`, and `state`; for example, `Arc<Database>` and `Database` are different types. `Plugin::state` sees services already registered at the time it is called.

## Request hooks

```rust
app.add_hook(Hook::PreHandler, async |mut request| {
    request.extensions_mut().insert(String::from("request-local value"));
    Ok(request.into())
});
```

Request hooks own `Request` and return `Result<HookOutcome>`. Return `HookOutcome::Continue(request)` (or `request.into()`) to continue, `HookOutcome::Respond(response)` to short-circuit, or `Err(error)` for centralized error handling.

| Stage | Available data / behavior |
| --- | --- |
| `Hook::OnRequest` | Matched route parameters, headers, and scoped services; body empty |
| `Hook::PreParsing` | Same data, before bounded wire-body collection; body empty |
| `Hook::PreValidation` | Full bounded body available; JSON still parsed explicitly by the handler |
| `Hook::PreHandler` | Final request processing before invoking the handler |
| `on_send` | Owns the serialized response and can change body, status, and headers |

Routing selects the scope before request hooks. Malformed path parameters fail before these hooks. Unknown paths and method mismatches run only root OnRequest/PreParsing hooks, followed by root error handling and on_send; they do not run a protected plugin's hooks merely because a prefix matches. Their handlers are never invoked.

PreParsing can inspect/change request headers, but does not replace the incoming stream or reinterpret framing already parsed by Hyper. Declared schemas are validated between PreValidation and PreHandler. Body parsing/validation failures skip PreHandler and the route handler. See [schemas.md](schemas.md) for formats and diagnostics. Body transformation and a pre-serialization payload hook require a richer body/payload API and are not exposed as placeholders.

Short-circuiting skips later request stages and the handler. The resulting response still runs on_send. Rejecting or responding before collection closes the connection, since unread bytes cannot be safely reused. Header mutations cannot change the selected route or method.

```rust
plugin.add_hook(Hook::PreHandler, async |request| {
    if request.headers().get("authorization").is_none() {
        return Ok(HookOutcome::Respond(
            Reply::new().status(StatusCode::UNAUTHORIZED).text("Credentials required")?
        ));
    }
    Ok(request.into())
});
```

This illustrates the control flow, not complete authentication or token validation. Phase 4 supplies [reusable security plugins](security.md), including a bearer verifier interface.

## Response and error hooks

```rust
plugin.on_send(async |context, mut response| {
    let _request_id = context.request_id;
    response.headers_mut().insert("x-service", "users".parse().unwrap());
    Ok(response)
});

plugin.add_error_hook(ErrorHook::OnError, async |context, error| {
    // Record selected diagnostics without exposing request values.
    let _diagnostic = (context.request_id, error.diagnostic().code.clone());
});
```

`HookContext` contains request ID, method, matched route template, and scoped `state::<T>()`. It intentionally excludes raw URLs, parameters, headers, and bodies. Do not log secrets from application state or custom error messages.

OnSend runs ancestor-first on normal, short-circuited, and error responses. The framework validates applicable response contracts after on_send, then recalculates Content-Length and suppresses HEAD/bodyless bodies. An on_send error, panic, or deadline invokes error observers and the nearest error renderer; on_send is not rerun, preventing recursion. Earlier successful send hooks are not rerun or preserved if their response is discarded by a later failure.

`set_error_handler` on a plugin overrides rendering for its subtree only. A child with no renderer inherits the nearest ancestor's renderer. `ErrorHook::OnError` observes each handled error without replacing the response. `ErrorHook::OnTimeout` observes framework request-deadline expiration before OnError. Observer panics are contained; observers cannot recursively trigger error rendering. Header/protocol failures before Hyper dispatch do not run these hooks.

The normal request deadline includes collection, request hooks, the handler, and successful response hooks. Error observation has a separate total `request_timeout` budget. Sending a newly rendered error response has one additional `request_timeout` budget; if that fails, its observer pass has a separate budget. These finite recovery budgets can extend wall-clock latency beyond the original request deadline. Synchronous callbacks and CPU-bound async code remain cooperative and cannot be preempted.

There are no Fastify-named on_response/on_request_abort stages. Phase 5 provides on_transport observations for local body consumption and request/response cancellation; neither dispatcher completion nor body consumption proves remote receipt. PreSerialization is also not exposed because Reply currently serializes inside the handler. The implemented hooks do not claim full Fastify lifecycle parity.

## Application lifecycle

```rust
app.add_application_hook(ApplicationHook::OnReady, async |context| {
    let _address = context.address;
    Ok(())
});
app.add_application_hook(ApplicationHook::OnClose, async |_context| Ok(()));
```

Application hooks receive `ApplicationContext` with scope ID, bound address, and effective scoped services. Each registration runs once per serve invocation; it is not duplicated into descendants. OnReady and OnListen run in scope registration order, parent before child, before the accept loop. The listener is already bound, and OnListen receives its actual address. Hooks must not wait for a request to this server before returning.

Shutdown stops accepting, drains/cancels connection tasks, then runs OnClose in reverse scope registration order (children before parents). Within a scope, callbacks retain registration order. Each callback has a `request_timeout` budget; the entire close phase has a separate `shutdown_timeout` budget. Connection draining has its own `shutdown_timeout`, so graceful shutdown may take up to both budgets. Close callback failures are collected while remaining callbacks are attempted, and the first error is returned. If the total close deadline expires, remaining callbacks cannot run.

OnReady/OnListen failure stops startup, closes the listener, and attempts all close hooks, including hooks in scopes whose startup was not reached. Write cleanup to tolerate partially initialized resources. The startup error takes precedence over cleanup errors. Invalid service requirements fail validation before any lifecycle hooks run.

Injection runs request hooks and validates services, but does not bind a listener or run application hooks. Initialize services explicitly for injection tests. Cancelling the serve future externally, forcibly killing the process, or aborting the runtime cannot guarantee async cleanup; supply the shutdown future for orderly shutdown.

## Inspect and run

```sh
cargo run -p rustify-web --example plugins
curl http://127.0.0.1:3000/health
curl -i http://127.0.0.1:3000/api/greeting
curl -H 'x-demo-access: allowed' http://127.0.0.1:3000/api/greeting
```

To inspect without starting the server:

```sh
cargo run -p rustify-web --example plugins -- /tmp/rustify-plugins.json
cargo run -p rustify-cli -- plugins --manifest /tmp/rustify-plugins.json --json
cargo run -p rustify-cli -- dependencies --manifest /tmp/rustify-plugins.json --json
```

Manifest version 3 retains the version 2 scope IDs on routes and local declarations for each scope: parent, prefix, plugin dependencies, service type names, required services, hook stages, on_send count, and custom error-renderer presence. Follow parent IDs for inheritance. Service values are never exported. The CLI validates graph structure, required service names, dependency visibility, prefixes, and route registration; it also compiles schemas offline, but cannot verify external service readiness. Version 1 remains readable for existing commands; plugin/dependency inspection requires a version 2 or later manifest. Version 3 adds enforced request and status-specific response contracts.

## Phase 5 transport observers

`on_transport` adds synchronous scoped observations for local body completion and request/response cancellation. These run outside the async send pipeline, do not certify remote delivery, and do not run during injection. Streaming request routes hand off input after PreParsing; send hooks see streaming response metadata without collecting it. See [transport.md](transport.md) for ownership, shutdown, and schema restrictions. Manifest version 4 adds streaming input declarations and transport observer counts.
