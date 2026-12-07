# Fastify reference review

Rustify was designed against Fastify commit `45a7975dd39237ec7c129564d6dc5248d3422f08`, reviewed on 2026-12-08. The upstream repository was cloned outside this workspace for source and test inspection. Rustify contains an independent Rust implementation rather than bindings or a line-by-line port.

| Reference reviewed | Rustify decision |
| --- | --- |
| [`lib/route.js`](https://github.com/fastify/fastify/blob/45a7975dd39237ec7c129564d6dc5248d3422f08/lib/route.js), package router dependency | Fallible startup registration; Matchit method trees; HEAD support |
| [`lib/request.js`](https://github.com/fastify/fastify/blob/45a7975dd39237ec7c129564d6dc5248d3422f08/lib/request.js), `lib/reply.js` | Owned Rust request data; consuming reply builder; Serde output |
| [`lib/handle-request.js`](https://github.com/fastify/fastify/blob/45a7975dd39237ec7c129564d6dc5248d3422f08/lib/handle-request.js), `lib/validation.js` | Explicit processing stages; explicit schema validation between PreValidation and PreHandler |
| [`lib/plugin-override.js`](https://github.com/fastify/fastify/blob/45a7975dd39237ec7c129564d6dc5248d3422f08/lib/plugin-override.js), `lib/decorate.js` | Parent-linked plugin scopes and inherited typed services |
| [`lib/errors.js`](https://github.com/fastify/fastify/blob/45a7975dd39237ec7c129564d6dc5248d3422f08/lib/errors.js) | Stable Rustify diagnostic codes; centralized error rendering |
| [`test/inject.test.js`](https://github.com/fastify/fastify/blob/45a7975dd39237ec7c129564d6dc5248d3422f08/test/inject.test.js), `test/hooks.test.js`, `test/schema-validation.test.js` | Shared request dispatch tests; scope isolation and hook-order tests |
| [`package.json`](https://github.com/fastify/fastify/blob/45a7975dd39237ec7c129564d6dc5248d3422f08/package.json) | Native replacements for Avvio, Find My Way, Ajv, and JSON serialization; no JavaScript dependencies |

The [Fastify lifecycle](https://fastify.dev/docs/latest/Reference/Lifecycle/) and [encapsulation documentation](https://fastify.dev/docs/latest/Reference/Encapsulation/) informed the scope/hook design. Rustify does not yet implement that full lifecycle. Its current dispatcher selects route scope before request hooks and bounded body collection, and JSON deserialization happens explicitly in handlers.

Find My Way’s README was also reviewed for radix-tree routing, parameter syntax, and static/parameter/wildcard precedence. The router design uses [Matchit's documented patterns and precedence](https://docs.rs/matchit/0.9.2/matchit/), not Fastify-specific regular expression or constraint routing. Rustify returns 405 with Allow for a known path and unsupported method; it does not reproduce Fastify's 404 choice for this case. Schemas now use an offline native Rust validator. Unlike Ajv configurations that coerce values, Rustify does not coerce request types or insert defaults; unlike schema serializers that omit fields, it validates without silently stripping allowed fields.

Shutdown uses Hyper connection-level graceful shutdown coordinated by Tokio task tracking and a deadline. See [Hyper's graceful shutdown model](https://hyper.rs/guides/1/server/graceful-shutdown/). No upstream example code was copied verbatim.

The reviewed Fastify [MIT license](https://github.com/fastify/fastify/blob/45a7975dd39237ec7c129564d6dc5248d3422f08/LICENSE) is retained in `THIRD_PARTY_NOTICES`. Rustify's own code is MIT licensed in `LICENSE`. Preserve upstream notices with any future code adaptation.
