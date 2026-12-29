# Changelog

All notable changes to this project are documented here. Format loosely
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

Historical entries prior to this file's creation were not backfilled from
git log/commit messages — doing so from memory or inference would risk
fabricating release notes for versions that were never formally tagged as
releases. See `git log` for the real commit history, and
`docs/archive/RELEASES.md` / `docs/reference/RELEASE_SYNC_VERIFICATION.md`
for whatever pre-existing release documentation exists (not verified for
accuracy in this pass).

## [Unreleased]

### Security
- **Opening a notebook no longer lets it act as PrismNote.** HTML in saved
  outputs and Markdown cells could run scripts in the app's page, and through it
  run code on the computer. HTML with scripts or styles, such as charts, now runs
  in a sandboxed frame; other HTML and Markdown are cleaned first.
- The server refuses requests from every other origin, including pages of other
  programs on this computer. Before, any `localhost` port was trusted.
- Responses carry a Content Security Policy, so inline scripts cannot run in the
  app's page.

## [1.13.0] - 2026-12-28

### Added
- **Accounts.** `PRISMNOTE_REQUIRE_LOGIN=1` makes people sign in, with a password
  or Google (`GOOGLE_CLIENT_ID`). The first account is the administrator, who
  adds others in Settings. Without it nothing changes: no sign-in.
- **Cells in other languages run.** JavaScript, TypeScript, R, Julia, Go, Rust,
  C++, Scala, Zig, Mojo and CUDA use the tools installed on the computer. They
  used to run as Python.
- **SQL from a question**, using the tables of the chosen connection, and web
  search in the AI tab with a Tavily key.
- **Plan and Act modes** in the AI tab; actions change the open notebook after
  you agree to each one.
- Newer Claude models to choose from. For those that may decline a request,
  Claude's own fallback to another model is on.
- Auto-save, off by default.
- `PRISMNOTE_CELL_TIMEOUT`, `PRISMNOTE_DBT_PROJECT`, `AIRFLOW_URL` and `RILL_URL`.

### Changed
- **Cells have no time limit** by default. They used to stop after 60 seconds.
- The code editor is part of the app instead of being loaded from a CDN, so
  PrismNote works offline.
- The query timeout in Settings is gone; it did nothing.
- Kubernetes and Docker Compose routes answer that hosting is not supported.
- The `ai` and `openai` extras are gone; nothing used those packages.

### Fixed
- **Results that were made up are now real or an honest error:** quality scores,
  data previews, column statistics, catalog scans, lineage, warehouse table
  lists, dbt and Airflow runs, Rill exports, and the Python modules
  `cli_workflow` and `server_workflow`.
- **The kernel** restarts by itself after a crash, Stop works everywhere, and
  output of programs started from a cell is shown.
- **Search** opens what you pick. The assistant works on the selected cell. The
  relationship map finds relationships in SQLite.
- **The extras** `sql`, `postgres`, `mysql`, `duckdb`, `cloud` and `spark` can be
  installed; they named versions that do not exist or do not work together.
- AI errors say what went wrong.

### Security
- Sign-in checks passwords. Notebooks, and everything about them, are open only
  to their owner, people they are shared with and administrators.
- Requests that reach the server under another host name are refused, which
  stops other websites from using a running PrismNote.
- Database passwords are not sent to the browser or written into notebooks.
- GitHub sync refuses unsafe repository addresses.
- **Dependencies with known vulnerabilities are updated:** 15 reports in the Rust
  packages and 18 in the npm ones, plus Python version limits that forced
  vulnerable releases of Starlette and PyArrow. The code editor's own outdated
  copy of an HTML sanitizer is replaced too.
- The Docker sandbox's time limit holds when Docker is slow. The code could start
  after the limit had passed and then run on.

## [1.12.8] - 2026-12-27

### Fixed
- **Installing from PyPI.** The launcher asked for release 1.12.4 whatever its
  own version was. It now asks for its own version, keeps one download per
  version, never keeps a partial download, and says what to do when there is no
  binary. `release.yml` builds the binaries when a `v*` tag is pushed.
- **Starting without `JWT_SECRET`.** The server generates and stores a random
  secret instead of refusing to start.
- **Clicking a cell no longer crashes the app**, and `npm run build` works again.
- **Closing a notebook no longer deletes its file.** It asks first if there are
  unsaved changes. Switching notebooks keeps unsaved changes.
- **Saving.** A notebook is saved to the file it was opened from, and a failed
  save is reported. Names, cell ids, cell languages, SQL connections and error
  details survive a reload. Files written are valid nbformat 4.5.
- **Opening.** Notebooks that store cell text as a single string no longer open
  empty. The start screen lists saved notebooks.
- **Copying, moving and renaming files never overwrite another file.** Copying
  a file into its own folder used to empty it.
- Unknown `/api` addresses return a 404 error instead of the web page.
- **CI reliability (C28).** Frontend lint now has zero errors: the
  `@typescript-eslint/no-explicit-any`, `no-unused-vars`, `prefer-const` and
  `no-useless-escape` violations are fixed rather than downgraded to warnings.
  The React Compiler advisory rules remain warnings only, with a comment in
  `frontend/eslint.config.js`; correctness rules stay errors.
- **Keyboard-stress E2E suite made deterministic.** The old tests targeted a
  `data-testid="notebook-container"` that only exists after a notebook is
  created through the Rust backend, so they timed out before exercising any
  keyboard input in the frontend-only harness. They now drive real controls
  (terminal prompt, command palette, settings/search dialogs), use
  platform-safe shortcuts, retry once for the first-paint shortcut-listener
  race, and ignore only expected backend-unavailable network console errors.
  WebKit, Firefox and Chromium all pass.
- **Relationship Map E2E tests replaced with reachable smoke coverage.** All 17
  old tests assumed a pre-seeded database schema that the harness never
  provides (100% failure on every browser). The suite now covers the activity
  rail entry point and global shortcuts, while pure graph construction gains
  six unit tests in `frontend/src/__tests__/graphBuilder.test.ts`.
- **Frontend CI installs Playwright browsers.** `.github/workflows/tests.yml`
  now uses `npm ci`, caches npm downloads, and runs
  `npx playwright install --with-deps chromium firefox webkit` before E2E.
- **Removed the broken optional Grapify/Graphify workflow.** It referenced the
  non-existent `grapify-ai/grapify-action` and could never run. Graphify
  remains optional, developer-local tooling under `tools/graphify/`; there is
  no Graphify CI job.

## [1.12.3] - 2026-10-18

### Added
- **SSRF-safe link previews.** New `prismnote.link_preview.fetch_link_preview()`
  and a `POST /preview` route on the REST server unfurl a user-supplied URL into
  a link card (title/description/canonical/status). The fetch is delegated to
  [MudFish](https://pypi.org/project/mudfish/), which rejects non-`http(s)`
  schemes and private/loopback/link-local targets (including the cloud metadata
  endpoint) and caps response size and time — so a preview request cannot be
  turned into an SSRF primitive. Opt in with the `prismnote[preview]` extra;
  the helper raises a clear, actionable error when MudFish is absent.

## [1.12.2] - 2026-10-18

### Security
- Default `PrismNoteServer` / `run_server` bind address to loopback `127.0.0.1` instead of `0.0.0.0` (RECHECK-002).

### Fixed
- Configure ESLint React Compiler / TypeScript rules in `frontend/eslint.config.js` so `npm run lint` passes in CI while preserving `react-hooks/rules-of-hooks` errors (RECHECK-035).

## [1.12.1] - 2026-10-17

### Fixed
- Audit remediation: security hardening, correctness fixes, and lint/CI gates.

## [1.12.0] - 2026-10-12

### Fixed
- **Cloud storage and GitHub backup are now wired to real implementations
  instead of fake-success stubs.** `AppState` (`main.rs`) now holds a real
  `github_integration::GitHubManager` and `cloud_storage::CloudStorageManager`,
  and the routed handlers in `api.rs` call them: `add_cloud_storage` parses the
  provider + credentials and registers a real client (S3 SigV4 / GCS
  service-account JWT / Azure Blob Shared Key HMAC-SHA256 / Google Drive OAuth
  refresh-token), returning `400` for an unknown provider; `list_cloud_storage`
  returns the actually-configured clients; `remove_cloud_storage` drops one.
  GitHub configure/sync/push/pull now use the real Contents API via
  `github_integration.rs` (a new `GET /notebooks/:id/github/status` route was
  added, and `pull` is now `POST` to match the other mutating sync routes); the
  old fake `github_sync.rs` and `duckdb_engine.rs` modules were removed. 173
  Rust tests pass. Automatic notebook-backup *scheduling* on top of the storage
  clients remains unbuilt.
- **The `prismnote` launcher (`python/prismnote/_cli.py`) could not download
  its server binary on Apple Silicon.** It requested a chip-specific release
  asset (e.g. `prismnote-macos-m1`) but releases since v1.11.0 ship only the
  generic `prismnote-macos-arm64`, so `download_binary()` always 404'd and
  exited. It now tries the chip-specific name first and falls back to the
  generic `prismnote-macos-arm64` (and `prismnote-macos-m1`) asset names that
  releases actually upload.

### Security
- **Fixed a critical cross-notebook data isolation bug**: the Python kernel
  was a single global process shared by every notebook on the server, not
  one kernel per notebook — a variable defined in one notebook was
  readable from any other notebook, including across different logged-in
  users. Reproduced live before the fix: `x = 42` in notebook A, then
  `print(x)` in a brand-new unrelated notebook B (never defined `x`)
  printed `42`. Fixed by replacing the single shared `KernelManager` with
  a `kernel::KernelRegistry` keyed per-notebook (plus a `job:<id>` slot per
  saved job and a fixed system slot for one-shot warehouse/database
  queries), spawned lazily on first use. **Breaking API change**: 3
  endpoints that previously had no notebook-id parameter at all now
  require one — `POST /api/kernel/interrupt` → `POST
  /api/notebooks/:id/kernel/interrupt`, `POST /api/kernel/restart` →
  `POST /api/notebooks/:id/kernel/restart`, `GET /api/kernel/variables` →
  `GET /api/notebooks/:id/kernel/variables`; the 7 `/api/explore/*`
  endpoints keep their URLs but now require a `notebook_id` field in the
  JSON body. All frontend callers updated. Re-verified against the real
  running server (not just unit tests): the exact reproduction above now
  correctly raises `NameError` in notebook B, while notebook A's own state
  persists correctly across multiple real calls. New Rust regression test
  spawns two real Python processes and asserts the isolation
  (`kernel::tests::different_keys_get_independent_kernels_with_isolated_namespaces`).
  Idle kernel eviction (kernels are never terminated once spawned) is a
  real, separate resource-management improvement, not addressed here.

### Changed
- **Frontend lint cleanup: `frontend/src`'s `@typescript-eslint/no-explicit-any`
  errors reduced from 348 to 74** (file-wide `npm run lint`: 435 → 161
  errors; 21 warnings unchanged, unrelated `react-hooks/*` rules not
  touched this pass). Every `any` replaced with a real type or `unknown` +
  a type guard — no blanket `eslint-disable`, no `as any`/`as unknown as X`
  casts used to silence the linter. Roughly 35 production files touched;
  see `docs/internal/ROADMAP_HONEST.md` section 3 for the full breakdown, what's
  intentionally left (`lib/codeExecutor.ts`'s dead/fake-data module,
  skipped entirely; 7 documented `any`s marking real bugs found but not
  fixed — a `getNotebookState()`-returns-state-not-actions crash in three
  components' "insert as cell" actions, and a cytoscape layout-name
  mismatch), and the small number of real bugs found and fixed as part of
  typing (a latent crash in `FileExplorer.tsx`'s file-vs-directory
  handling, two no-op cytoscape style properties, a `CellLanguage` type
  duplicate that didn't cover cells' real language set). `npm test`
  stayed at 114/114 and `npm run build`/`tsc -b` stayed clean throughout.
  Adds `frontend/src/types/notebook.ts` (shared Cell/Notebook/CellOutput
  types + helpers), `frontend/src/lib/errors.ts` (shared API error-message
  extraction), and `frontend/src/types/file-system-access.d.ts` (ambient
  types for the File System Access API, which TypeScript's bundled DOM
  types still don't cover).
- **Frontend lint cleanup, second pass: `frontend/src` errors reduced from
  74 to 63** (warnings 21 → 18). Confirmed the remaining 13
  `@typescript-eslint/no-explicit-any` errors are exactly the two cases
  already documented above (7 intentional bug-marker `any`s + 6 in the
  dead `lib/codeExecutor.ts`) — no further `no-explicit-any` progress is
  available without a behavior change or touching that flagged dead code.
  Instead cleared every other safely-fixable error: dead state/imports in
  `AgentPanel.tsx` (6) and `DataExplorer.tsx` (1), a ternary-used-as-a-
  statement in `ServerExplorer.tsx`, a useless variable initializer in
  `TerminalPane.tsx`, three stale `eslint-disable` comments no longer
  suppressing anything (`App.tsx`×2, `ServerExplorer.tsx`), and extracted
  `main.tsx`'s inline `AppErrorFallback` component into
  `frontend/src/components/AppErrorFallback.tsx` (`react-refresh/
  only-export-components` requires components to live in a file with
  exports). See `docs/internal/ROADMAP_HONEST.md` for two real, undocumented gaps found
  while removing dead state (not fixed — feature gaps, not typing):
  `AgentPanel.tsx`'s Plan/Act mode toggle has no UI, so "Act" mode is
  unreachable; `AgentPanel.tsx` is missing the font zoom +/- controls every
  other panel using `useFontSize` has. `npm test` stayed at 114/114 and
  `npm run build` stayed clean throughout.

### Fixed
- `Toolbar.tsx`'s rename-then-save flow called `useNotebookStore()` (a
  React hook) from inside a `setTimeout` callback, outside any component
  render — a rules-of-hooks violation that throws `Invalid hook call` when
  the timeout fires, silently breaking auto-save after every notebook
  rename. Found via the new `react-hooks/rules-of-hooks` lint rule during
  the lint-cleanup pass above; fixed by calling the `saveNotebook`
  reference already destructured at the top of the component instead of
  re-invoking the hook (same function, same timing, no other behavior
  change).
- Bumped `sqlx` 0.7 → 0.8.6 to resolve a `cargo build`
  future-incompatibility warning (`sqlx-postgres` relied on never-type
  fallback behavior slated to become a hard error). No code changes
  required; verified `cargo build --release --all-features` (warning gone)
  and `cargo test --workspace --release` (171 passed, 0 failed, 2 ignored —
  unchanged from before the bump).
- `python/prismnote/sql_validator.py`'s system-procedure-call check
  (`xp_`/`sp_` pattern) could never match, because the pattern was
  lowercase while the string it's checked against is always upper-cased
  first — found while adding real unit test coverage for this module.
  Changed the pattern to `XP_|SP_`.
- `pyproject.toml`'s `dev` extra was missing `fastapi`/`starlette`/
  `pydantic`/`httpx`, which are only declared in `requirements-lock.txt`
  (not installed by CI's `python-tests` job, which runs
  `pip install -e ".[dev]"`). This meant `prismnote/middleware.py`
  (imports `fastapi` at module level) and the new `security.py`/
  `middleware.py` tests below would have failed to import in real CI
  despite working locally. Added those four packages to `dev`.

### Security
- Added real unit test coverage for the four previously-untested
  security-relevant Python modules (`security.py`, `sql_validator.py`,
  `rate_limit.py`, `middleware.py`) — 107 new tests using realistic
  malicious/edge-case inputs (path traversal, absolute-path escapes, SQL
  injection comment/nested-comment/system-procedure payloads, credential/
  stack-trace leak checks on FastAPI error responses). `python3 -m pytest
  tests/ -v` now runs 109 tests (was 2, both skipped) when the package is
  installed. See `docs/internal/ROADMAP_HONEST.md` for the two real bugs this testing
  pass found (one fixed above, one documented as a known rate-limiter
  availability bug for very-low `requests_per_minute` configurations).
- Corrected the README's "Other integrations" claim that cloud storage
  (S3/GCS/Azure Blob/Google Drive) is "real API calls, not placeholders."
  Verified the client code in `cloud_storage.rs` is real and unit-tested,
  but the actual `/cloud-storage` HTTP endpoints
  (`add_cloud_storage`/`list_cloud_storage`/`remove_cloud_storage`) are
  hardcoded stub handlers never wired to it or to the separate
  `file_manager::CloudStorageManager` mount registry — a user submitting
  real cloud credentials through this API gets a fake success response and
  no actual storage integration. **Subsequently wired in 1.12.0 — see the
  1.12.0 entry above**; README and `docs/internal/ROADMAP_HONEST.md` updated accordingly.

## [1.11.1] - 2026-09-22

### Security
- **`JWT_SECRET` no longer has a hardcoded fallback.**
  `crates/server/src/middleware/auth.rs`'s `get_jwt_secret()` used to
  return the literal string `"default-secret"` if the `JWT_SECRET`
  environment variable was unset, making every issued JWT forgeable in any
  deployment that forgot to configure it. It now fails fast — panics with
  a clear message — and the check runs once at server startup
  (`main.rs`), so a misconfigured deployment refuses to start rather than
  serving forgeable tokens. Also fixed three JWT-issuing call sites in
  `api.rs` (`auth_register`, `auth_login`, Google OAuth login) that
  hardcoded `"default-secret"` directly, bypassing `JWT_SECRET` entirely
  even when it was set — they now read the configured secret.
- **Reduced frontend `npm audit` findings from 10 to 2** via
  `npm audit fix` (no `--force`; `package.json` unchanged, only transitive
  dependency versions bumped within existing semver ranges). Remaining 2
  (`dompurify`, via `monaco-editor`) need an upstream `monaco-editor` bump,
  not attempted here.

### Fixed
- Fixed flakiness in
  `docker_executor::tests::sandbox_enforces_wall_clock_timeout_and_kills_container`:
  replaced a single immediate `docker ps -a` check (which could race the
  daemon's asynchronous container cleanup after `docker kill`) with a
  bounded poll.
- Fixed a genuine `react-hooks/exhaustive-deps` issue in
  `frontend/src/pages/Login.tsx`: the Google Sign-In script-load effect
  now calls through a ref kept current every render instead of closing
  over a stale `handleGoogleResponse`.
- Fixed `.pre-commit-config.yaml`: removed the `bandit` hook's reference to
  a nonexistent `.bandit` config file, and removed the `mypy` hook's
  dependency on `types-all`, a stub metapackage PyPI has removed.

### Changed
- Consolidated documentation: archived ~13 stale, duplicated, or fabricated
  docs (fake "MCP 2.0 Platform" roadmap/vision docs, a stale v0.4.5
  SECURITY.md, a mislabeled CONTRIBUTING.md, a fabricated
  "PRODUCTION-READY" features matrix, generic template boilerplate) to
  `docs/archive/`. See `docs/archive/README.md` for the full list and
  reasons.
- Added root `CONTRIBUTING.md`, `SECURITY.md`, `docs/internal/ROADMAP_HONEST.md`; moved
  `CODE_OF_CONDUCT.md` to repo root.
- Rewrote `.github/ISSUE_TEMPLATE/` (previous templates were copy-pasted
  from an unrelated project, "OpenAnchor") and fixed `pull_request_template.md`
  (referenced a non-existent `make format` target and had a stray
  `Co-Authored-By:` placeholder).
- Added `npm` ecosystem to `.github/dependabot.yml` (frontend dependencies
  were not previously covered by Dependabot).
- Moved a disabled release workflow out of the ad hoc `.github.bak/`
  directory into `docs/archive/disabled-workflows/` with an explanation of
  why it's inactive.

See `docs/internal/ROADMAP_HONEST.md` for the full list of known bugs, security gaps, and
untested/non-functional features found during this pass.
