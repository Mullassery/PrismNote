# PrismNote

A fast, local-first, Jupyter-compatible data-science notebook with built-in AI.

<!-- badges:start -->
[![PyPI Version](https://img.shields.io/pypi/v/prismnote?logo=pypi&logoColor=white)](https://pypi.org/project/prismnote/)
[![PyPI Downloads](https://img.shields.io/pypi/dm/prismnote?label=downloads%2Fmonth&logo=pypi&logoColor=white)](https://pypistats.org/packages/prismnote)
[![Python Versions](https://img.shields.io/pypi/pyversions/prismnote?logo=python&logoColor=white)](https://pypi.org/project/prismnote/)
[![License](https://img.shields.io/github/license/Mullassery/PrismNote)](https://github.com/Mullassery/PrismNote/blob/main/LICENSE)

[![CI](https://github.com/Mullassery/PrismNote/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Mullassery/PrismNote/actions/workflows/ci.yml)

[![GitHub Stars](https://img.shields.io/github/stars/Mullassery/PrismNote?style=social)](https://github.com/Mullassery/PrismNote/stargazers)
[![GitHub Forks](https://img.shields.io/github/forks/Mullassery/PrismNote?style=social)](https://github.com/Mullassery/PrismNote/forks)
[![Last Commit](https://img.shields.io/github/last-commit/Mullassery/PrismNote)](https://github.com/Mullassery/PrismNote/commits/main)
[![Open Issues](https://img.shields.io/github/issues/Mullassery/PrismNote)](https://github.com/Mullassery/PrismNote/issues)
<!-- badges:end -->

## What it is

PrismNote is a data-science notebook served by a single executable: a Rust (Axum) backend, a React + TypeScript (Vite) frontend embedded in the release binary, and a thin Python launcher on PyPI that downloads the matching prebuilt server binary on first run. It executes code in 15+ languages, runs SQL against local engines and 9+ databases, sandboxes untrusted/AI-generated code in disposable Docker containers, and provides integrated code assistance via Claude, OpenAI, or a local Ollama model. The core notebook semantics (cross-cell state, real error handling, per-notebook kernel isolation, `.ipynb` import/export) are verified to match real Jupyter behavior.

## Features / Highlights

- **Jupyter-compatible kernel semantics** — cross-cell state, real tracebacks, and per-notebook kernel isolation (a regression that used to share one global Python namespace across notebooks is fixed and re-verified live).
- **SQL cells against real backends** — SQLite and DuckDB (embedded, no server), PostgreSQL and MySQL via real servers; all covered by integration tests with genuine `CREATE TABLE`/`INSERT`/`SELECT` round trips.
- **Cloud warehouse connectors** — real connection + query execution for Snowflake, BigQuery, Redshift, Azure Synapse, Databricks, Athena (real SigV4), Presto, and Trino.
- **Sandboxed code execution** — each run spawns a brand-new disposable Docker container: no network by default, memory/CPU/process limits, a wall-clock timeout, and real stdout/stderr/exit-code capture.
- **Integrated AI, privacy-friendly** — code explain/fix/complete, NL-to-SQL, and RunPod fine-tuning, all disabled until you configure a provider (including local Ollama).
- **Key integrations** — dbt (real CLI + manifest/run-result parsing), GitHub (Contents API backup/sync), Airflow REST, Kubernetes (`kubectl`), RunPod GraphQL, and real cloud-storage clients for S3/GCS/Azure Blob/Google Drive.
- **SSRF-safe link previews** — unfurl user-dropped URLs into link cards via MudFish (`prismnote[preview]`); private/loopback/link-local targets (including the cloud metadata endpoint) and non-`http(s)` schemes are rejected before any request is made.
- **Single-binary distribution** — the release build embeds the frontend; `pip install prismnote` gives you one command to run.

## Who it's for / Use cases

- Data scientists and analysts who want the Jupyter experience **plus** real SQL and warehouse access from the same notebook — no separate BI tool.
- People running **untrusted or AI-generated code** who want real container sandboxing (no network, enforced limits, timeout) rather than in-process execution.
- Local-first users who don't want a heavyweight hosted notebook platform; everything runs on your machine by default.

## What it is not

- **No prebuilt binary for Windows/Linux yet.** The published release binary is macOS Apple Silicon only; other platforms must build from source.
- **MongoDB is not implemented** (an explicit error, not fake success).
- **Data-quality scoring is not wired to real execution** — the two scoring code paths are the one integration still without a working implementation.
- **Idle kernels are never evicted** (resource management improvement, not a correctness gap).
- **Not without known gaps.** Backend tests pass (120, plus 120 frontend vitest); frontend lint has zero errors (61 advisory React Compiler warnings) and Playwright E2E passes on Chromium, Firefox and WebKit (207 tests). Remaining gaps are tracked in `docs/internal/ROADMAP_HONEST.md`.
- The PyPI metadata says `Development Status :: 5 - Production/Stable`; the repo's own docs are more honest — this is actively developed single-maintainer software, and `docs/internal/ROADMAP_HONEST.md` is the source of truth for what's broken or unverified.

## Project status

`v1.12.x` (PyPI). Active and CI-green for build/tests; the honest, current set of bugs and gaps is maintained in [docs/internal/ROADMAP_HONEST.md](docs/internal/ROADMAP_HONEST.md). Release history: [CHANGELOG.md](CHANGELOG.md) and GitHub Releases.

## What is tested

**Well**: automated tests run the real code, including failures, against the real database or service it needs. **Partly**: only some paths are tested, or a local stand-in replaces the outside service. **No**: no automated test runs it. Try anything not marked **Well** with your own setup before you rely on it.

| Area | Tested | How | Not tested |
|---|---|---|---|
| Notebook kernel, files, permissions | **Well** | 190 Rust tests with a real Python kernel | No known gap |
| SQLite and DuckDB cells | **Well** | Real databases | No known gap |
| PostgreSQL cells | **Partly** | One round trip on a real server. The test passes without running when there is no server | Permissions, large results |
| MySQL cells, Docker sandbox | **Partly** | The tests pass without running when there is no server or no Docker | They have not run in CI |
| Web interface | **Partly** | 131 unit tests, and browser tests | Several people working at once |
| Python helpers (`security`, `rate_limit`, `sql_validator`) | **Partly** | Unit tests | Not connected to the server. `security` and `middleware` need FastAPI, which `pip install prismnote` does not add |
| Cloud warehouses, Kubernetes, storage | **No** | Only the shape of requests | Real accounts |
| Extras `sql`, `postgres`, `duckdb`, `cloud`, `spark` | **No** | No test | They cannot be installed at the moment |

Last checked: 2026-12-27.

## Semantic notebook diff/merge

Reviewing `.ipynb` changes in Git is noisy because outputs and cell ids change.
The optional nbdime adapter gives semantic diffs and three-way merges:

```bash
pip install "prismnote[nbdime]"
python -m prismnote.notebook_diff diff base.ipynb current.ipynb
python -m prismnote.notebook_diff merge base.ipynb local.ipynb remote.ipynb --out merged.ipynb
```

It never rewrites a notebook unless `merge` is explicitly called. Output-only
changes are ignored by nbdime rather than shown as code changes.

## Installation

```bash
pip install prismnote
prismnote
```

On first run, the thin Python launcher (`python/prismnote/_cli.py`) downloads the matching prebuilt server binary from [GitHub Releases](../PrismNote/releases) and execs it. Releases up to 1.12.7 do not include the binaries the launcher needs. From the next release on, [`release.yml`](.github/workflows/release.yml) builds them for macOS (Apple Silicon and Intel), Linux (x86_64 and ARM64) and Windows (x86_64). Until then, and on other platforms, build from source:

```bash
git clone ../PrismNote
cd PrismNote
make build          # builds the frontend first and embeds it into the binary
```

`make build` is the only path that produces a binary that serves the UI (`target/release/prismnote`). A bare `cargo build --release` builds a backend with no frontend assets.

Requirements: Rust (stable), Node 20.19+ (Vite 8), and Docker for sandboxed code execution.

## Quick start

```bash
pip install prismnote
prismnote             # serves the app; printed URL, default http://localhost:8000
prismnote --port 9000 # or PRISMNOTE_PORT=9000; always binds 127.0.0.1
prismnote --version
```

Create a notebook, add a SQL cell, and query, e.g., a local DuckDB file — or a Python cell and run it. Enable AI/config by copying [`.env.example`](.env.example) to `.env` (Google Sign-In and AI features are disabled until configured).

## Usage

- **SQL backends:** SQLite and DuckDB run embedded with no server required; PostgreSQL/MySQL need a reachable server. MongoDB returns an explicit not-implemented error.
- **Sandboxed languages:** Python, Bash/shell, JavaScript (Node), Ruby — each run in a fresh, limited, disposable Docker container (requires Docker).
- **Warehouse queries:** Snowflake, BigQuery, Redshift, Azure Synapse, Databricks, Athena, Presto, Trino via `crates/server/src/cloud_warehouse/`.
- **Cloud storage:** S3, GCS, Azure Blob, Google Drive clients wired to the `/cloud-storage` API (unit-tested HTTP clients; automatic notebook-backup scheduling on top is not yet built).
- **AI/MCP:** see [docs/guides/AI_MCP_INTEGRATION.md](docs/guides/AI_MCP_INTEGRATION.md) and the MCP examples in [`examples/`](examples/).
- **Development:** backend on `http://localhost:8000` (`cargo run`); frontend dev server on `http://localhost:5173` (`cd frontend && npm install && npm run dev`).

## Documentation

- [docs/README.md](docs/README.md) — documentation index
- [Getting Started](docs/guides/GETTING_STARTED.md) · [Multi-Language Support](docs/guides/MULTI_LANGUAGE_SUPPORT.md) · [Multi-Terminal](docs/guides/MULTI_TERMINAL_GUIDE.md) · [Execution Backends](docs/guides/EXECUTION_BACKENDS.md)
- [API Reference](docs/reference/API_REFERENCE.md) · [Settings](docs/reference/SETTINGS_REFERENCE.md) · [Security](SECURITY.md)
- [docs/internal/ROADMAP_HONEST.md](docs/internal/ROADMAP_HONEST.md) — verified list of what's broken, untested, or not built

## Known issues and deferred work

**Blocked / failed:**
- Publish a release with binaries: push a `v*` tag, wait for `release.yml`, then upload to PyPI.
- Idle kernel eviction.

**Rejected / deferred:**
- MongoDB, CRDT collaboration, and cloud SaaS.

Full shipped/blocked/rejected detail: [`docs/internal/QUEUE_STATUS.md`](docs/internal/QUEUE_STATUS.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) (dev setup, real test/lint commands) and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). Security issues: report via [SECURITY.md](SECURITY.md), not public issues.

## Related projects

- [MudFish](../MudFish) — Rust-native web crawling and intelligence engine; feed crawl results into notebooks and RAG pipelines
- [ClusterAudienceKit](../ClusterAudienceKit) — RFM analysis, K-Means clustering, CLV, churn detection, and lookalikes for data science work
- [PyReverseETL](../PyReverseETL) — quality-validated data activation with audit trail and lineage, a natural step after analysis
- [PyInferenceManager](../PyInferenceManager) — multi-provider LLM inference executor, complements PrismNote's AI integration
- [PyCustomerHub](../PyCustomerHub) — open-source, event-driven Customer Data & Engagement Platform (Rust + TypeScript)

[Browse all projects →](../Mullassery-profile)

## License

Apache License 2.0. See [LICENSE](LICENSE) for the full terms.