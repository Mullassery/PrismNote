# Security Policy

Current version as of this document: **1.11.0**. This file replaces a stale
copy (`docs/archive/SECURITY_STALE_v0.4.5_BETA.md`) that described a
0.4.5-era "no production use, beta" state that no longer reflects the
current codebase.

## Reporting a vulnerability

**Do not open a public GitHub issue for a security vulnerability.**

Email **mullassery@gmail.com** with:
- A description of the vulnerability and its impact
- Steps to reproduce
- A suggested fix, if you have one

This is a single-maintainer project — there is no dedicated security team
and no guaranteed response time. Reports will be acknowledged as soon as
possible.

## Known security-relevant facts (verified 2026-09-19)

### SQL injection defense

`crates/server/src/query_validator.rs` implements query-string validation
before SQL cells run: a blocklist of privilege-escalation keywords
(`GRANT`, `REVOKE`, `EXEC`, `xp_`/`sp_` prefixes, `OUTFILE`/`LOAD_FILE`), a
100KB length cap, comment stripping to prevent bypass, and detection of
smuggled multi-statement injection (e.g. `SELECT 1; DROP TABLE users`). This
is defense-in-depth, not parameterization — the module's own header comment
states it directly: "This is NOT a complete protection; use parameterized
queries for actual execution." Ordinary DDL/DML (`CREATE`/`INSERT`/`DROP`
etc.) is deliberately allowed, since these are the user's own credentialed
database connections and running SQL they typed themselves is the product's
core function, not an attack. 8 unit tests cover the validator
(`cargo test query_validator::tests`, all passing as of this pass).

We have not audited whether every execution path (SQLite/DuckDB/Postgres/
MySQL/cloud-warehouse connectors) actually uses parameterized queries
end-to-end versus string interpolation. This needs a dedicated audit — see
`docs/internal/ROADMAP_HONEST.md`.

### Sandboxed code execution

`docker_executor.rs` runs untrusted/AI-generated code in a disposable Docker
container (`docker run --rm`) with `--network=none` by default, and
memory/CPU/process/wall-clock limits. Verified by passing tests
(`cargo test docker_executor::tests`) covering no-network-access, memory
limits, and stdout/stderr/exit-code capture. One test in this area
(`sandbox_enforces_wall_clock_timeout_and_kills_container`) is flaky under
concurrent test-suite load — see `docs/internal/ROADMAP_HONEST.md` for detail. This
requires a working Docker install; if Docker is unavailable, sandboxed
execution is unavailable (fails, not silently degraded).

### Enterprise auth (AAD / LDAP / generic OAuth)

`crates/server/src/enterprise_auth.rs` explicitly does **not** implement
AAD, LDAP, or generic-OAuth-provider login — `authenticate_aad`,
`authenticate_ldap`, and `authenticate_oauth` return errors stating the
token-exchange / bind / user-lookup logic is not implemented, rather than
fabricating a session. Do not deploy this expecting real SSO — it does not
exist yet.

### Secrets / credentials

- `.env.example` documents required environment variables; no secrets are
  committed to the repo (checked: no `.env` file, no obvious API keys or
  tokens found in tracked files during this pass — see also the prior
  "scrub leaked PyPI token" commit `4245d96` in git history, which is why
  this check matters here specifically).
- **Fixed 2026-09-21: `JWT_SECRET` no longer has a hardcoded fallback.**
  `crates/server/src/middleware/auth.rs`'s `get_jwt_secret()` previously
  returned the literal string `"default-secret"` if the `JWT_SECRET`
  environment variable was unset. Three JWT-issuing call sites in `api.rs`
  (`auth_register`, `auth_login`, Google OAuth login) additionally
  hardcoded `"default-secret"` directly, bypassing `JWT_SECRET` entirely
  even when it *was* set. Both are fixed: all JWT-issuing call sites use
  `get_jwt_secret()`, which has no hardcoded value. If `JWT_SECRET` is
  unset, the server generates a random secret on first run and stores it in
  `~/.prismnote/jwt_secret`, readable only by its owner. (It first refused to
  start instead, which made a plain `pip install prismnote` unusable.) To
  manage the secret yourself, set `JWT_SECRET` to a strong, random value
  (e.g. `openssl rand -hex 32`).

### Known-vulnerable dependencies (`npm audit` in `frontend/`)

Fixed 2026-09-21: `npm audit fix` (no `--force`, no direct/major dependency
bumps — only transitive patch/minor versions within existing semver
ranges) resolved 8 of 10 known advisories (`brace-expansion`,
`browserslist`, `nanoid`, `postcss`, and others pulled in transitively).
Verified: `frontend/package.json` unexpectedly unchanged, `npm test` still
114/114, `npm run build` still succeeds.

2 vulnerabilities remain (1 low, 1 moderate) — `dompurify`, pulled in
transitively via `monaco-editor`, has no fix available without an upstream
`monaco-editor` bump. Not fixed in this pass — see `docs/internal/ROADMAP_HONEST.md`.

## Compliance

This project makes no claim of SOC 2, HIPAA, GDPR, PCI DSS, or ISO 27001
compliance or certification.

## Supported versions

Only the latest released version is supported. There is no LTS branch.
