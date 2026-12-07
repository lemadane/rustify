# Security policy

Rustify is pre-release software. No version has a security-support commitment,
and this repository has not received an independent security audit.

Do not put secrets or an exploitable, undisclosed vulnerability in a public issue.
Before public deployment, the release owner must establish and publish a private
reporting address or enable private vulnerability reporting on the canonical
repository. Neither destination has been configured here; this is a release gate.
Do not assume that the unrelated crates.io package named rustify-cli is maintained
by this project.

Reports should identify the affected revision, enabled features, reproduction,
impact, and any proposed mitigation. Dependency advisories are checked in CI
(including weekly scheduled runs); findings and exceptions must be recorded in
[the release review](docs/release/security-review.md). No blanket advisory ignores.

See [security plugin semantics](docs/security.md), [transport limits](docs/transport.md),
and [tooling trust boundaries](docs/tooling.md). Applications remain responsible for
authorization, CSRF defenses, key rotation, trusted proxies, and deployment limits.
