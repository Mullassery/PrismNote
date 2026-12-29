# Security Policy

Checked against the code on 2026-12-28 (1.13.0).

## Reporting a vulnerability

**Do not open a public GitHub issue for a security vulnerability.**

Email **mullassery@gmail.com** with:
- A description of the vulnerability and its impact
- Steps to reproduce
- A suggested fix, if you have one

This is a single-maintainer project — there is no dedicated security team
and no guaranteed response time. Reports will be acknowledged as soon as
possible.

## What PrismNote protects, and what it does not

- **Cells are not sandboxed.** A cell can do anything the account that started
  PrismNote can do. Don't run notebooks you don't trust.
- **Opening a notebook does not run its code.** HTML in its outputs may run
  scripts, but in a sandboxed frame that PrismNote's server refuses. That frame
  can still load things from the internet.
- **The server listens on 127.0.0.1 only** and refuses requests under other host
  names or from other web pages. Hosting it on a network is not supported.
- **Without `PRISMNOTE_REQUIRE_LOGIN=1` there is no sign-in**: any program or
  person using the computer can use PrismNote.
- **With it**, people sign in with a password (stored as a bcrypt hash) or
  Google. A session lasts 7 days, in a cookie that page scripts cannot read.
  The app shows people only their own notebooks and those shared with them.
- **Accounts are not a wall between people who don't trust each other.** Whoever
  can run a cell can read every file PrismNote can, including other people's
  notebooks, saved database passwords and AI keys. Databases, scheduled jobs and
  AI settings are shared on purpose.
- **AI help sends your code, and table and column names, to the provider you set
  up.** With Ollama they stay on the computer. Text that looks like a key or
  password is removed from what the AI tab and assistant send, which catches
  common forms, not all.

## Details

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

SQL that you or the AI write runs as written. Whether every query PrismNote
builds itself uses parameters has not been audited.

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

### Dependencies

Checked on 2026-12-28. `npm audit` (in `frontend/`) and `cargo audit` report no
known vulnerabilities. PyPI lists none for the newest versions the Python extras
and `requirements-lock.txt` allow.

- **`npm audit` cannot see everything.** Monaco, the code editor, carries its own
  copy of the DOMPurify HTML sanitizer. The build replaces it with the patched
  npm package (`patchedMonacoSanitizer` in `frontend/vite.config.ts`).
- `cargo audit` warns that the date library `chrono` is no longer maintained. It
  has no known vulnerability.
- DuckDB is held on 1.x; version 2 is a major change.
- On Python 3.9 the `dev` extra still installs a Starlette with known problems,
  because no fixed release supports 3.9. Only the tests use it.

## Compliance

This project makes no claim of SOC 2, HIPAA, GDPR, PCI DSS, or ISO 27001
compliance or certification.

## Supported versions

Only the latest released version is supported. There is no LTS branch.
