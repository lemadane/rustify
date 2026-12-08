# rustify-security

Optional CORS, bearer authorization, signed cookies, sessions and rate limiting.

Early development; API stability is not promised before a public release. Package names are provisional. See the workspace README and docs for usage and operational limits.

Enable the independent `session-auth` feature for explicit cookie-session auth
endpoints, verifier/current-user callbacks, and CSRF protection compatible with
PrimalJS Auth. See [the integration guide](../../docs/session-auth.md).
