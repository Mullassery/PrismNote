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

PrismNote is a data-science notebook that runs on your own machine. It opens and saves standard Jupyter `.ipynb` files, runs Python in a real Jupyter kernel, and queries databases from SQL cells. AI help is optional.

It is one program: a Rust server with the React interface built in. The Python package is a small launcher that downloads the right server for your computer the first time you run it.

## Installation

```bash
pip install prismnote
prismnote             # then open http://localhost:8000
prismnote --port 9000 # or set PRISMNOTE_PORT=9000
```

You need Python 3.8 or later. The first run downloads the server (65 to 90 MB) from [GitHub Releases](https://github.com/Mullassery/PrismNote/releases) for:

| System | Processor |
|---|---|
| macOS | Apple Silicon, Intel |
| Linux (glibc 2.34 or later, such as Ubuntu 22.04) | x86_64, ARM64 |
| Windows | x86_64 |

**Upgrade if you have 1.12.7 or an earlier 1.12 release:** those launchers ask for a server that was never published. Use `pip install --upgrade prismnote`.

On other systems, build from source with stable Rust and Node 20.19 or later:

```bash
git clone https://github.com/Mullassery/PrismNote
cd PrismNote
make build            # creates target/release/prismnote
```

Use `make build` rather than `cargo build` alone, which leaves out the web interface.

## New in 1.13.0

- **Sign-in with accounts**, if you want it. See [Accounts](#accounts).
- **Cells in other languages** run in that language. Before, they ran as Python.
- **SQL from a question**, and an assistant that changes your notebook after you agree to each step.
- **No made-up results.** Quality scores, previews, the catalog, lineage, dbt and Airflow show real data or say what is missing.
- **Works offline.** The code editor no longer loads from the internet.
- **Security updates** for packages with known vulnerabilities.

**When you upgrade:** cells no longer stop after 60 seconds; set `PRISMNOTE_CELL_TIMEOUT` if you want a limit. The `ai` and `openai` extras are gone; nothing used them. The full list is in the [changelog](https://github.com/Mullassery/PrismNote/blob/main/CHANGELOG.md).

## Features

- **Jupyter-compatible notebooks.** Each notebook has its own Python kernel, variables carry over between cells, and errors show real tracebacks. Files are saved as valid nbformat 4.5.
- **SQL cells.** Pick SQL as the cell language and choose a saved SQLite, DuckDB, PostgreSQL or MySQL connection. Or start a Python cell with a line containing only `%sql` to query your pandas DataFrames by name (needs `pip install duckdb`).
- **Other languages.** JavaScript, TypeScript, R, Julia, Go, Rust, C++, Scala, Zig, Mojo and CUDA cells run if that language is installed on your computer. Each cell runs as its own program, so it does not share variables with other cells.
- **Shell and Markdown.** Start a cell with `%sh`, `!command` or `%md`.
- **Data tools.** Browse data files, profile columns and build charts without writing code.
- **Data catalog.** See tables, columns likely to hold personal data, quality checks, where a column comes from, and how database tables relate.
- **AI help, off by default.** Explain, fix, complete and edit code, or write SQL from a question, with Claude, OpenAI or a local Ollama model. Set it up in Settings.
- **Git and a terminal** inside the app.
- **Scheduled jobs**, with export to an Airflow DAG.

## Who it's for

- Data scientists and analysts who want notebooks and SQL in one place.
- People who prefer a tool that runs locally instead of a hosted platform.

## Limits to know about

- **Notebook cells are not sandboxed.** They run with your own permissions, as in Jupyter, so don't run code you don't trust. A Docker sandbox for Python, shell, JavaScript and Ruby exists, but only through the API.
- **For one computer.** The server listens on 127.0.0.1 only, and hosting it for others is not supported. People who share the computer can have [separate accounts](#accounts).
- **Cells have no time limit** unless you set `PRISMNOTE_CELL_TIMEOUT`. `input()` does not work; use `prism.input(name)`.
- **Kernels keep running** until you restart them or stop the server.
- **Only through the API, with no screen in the app:** cloud storage, GitHub sync, dbt, Airflow runs, Rill dashboards and comments.
- **Not built:** Kubernetes deployment, and fine-tuning beyond recording a job. The API says so instead of pretending.
- **Auto-save is off** until you turn it on in Settings.
- **MongoDB is not supported.**

## Project status

Actively developed by a single maintainer. Changes in each version are in the [changelog](https://github.com/Mullassery/PrismNote/blob/main/CHANGELOG.md).

## What is tested

**Well**: automated tests run the real code, including failures, against the real database or service it needs. **Partly**: only some paths are tested, or a local stand-in replaces the outside service. **No**: no automated test runs it. Try anything not marked **Well** with your own setup before you rely on it.

| Area | Tested | How | Not tested |
|---|---|---|---|
| Notebook kernel, files, permissions | **Well** | 225 Rust tests with a real Python kernel | Very long runs, Windows |
| Accounts and sign-in | **Well** | Rust tests of passwords, sessions and who may open what | Google sign-in with a real Google account |
| Other languages | **Partly** | The menu is checked against the kernel, and JavaScript is run | Languages not installed on the test computer |
| AI features | **Partly** | Local stand-ins for Ollama, Claude, OpenAI and Tavily | The real services |
| dbt, Airflow, Rill | **Partly** | Saved examples of their files and answers | Real dbt, Airflow and Rill projects |
| SQLite and DuckDB cells | **Well** | Real databases | No known gap |
| PostgreSQL cells | **Partly** | One round trip on a real server. The test passes without running when there is no server | Permissions, large results |
| MySQL cells | **Partly** | One round trip on real MySQL 8 servers, with and without encryption. The test passes without running when there is no server | Permissions, large results |
| Docker sandbox | **Partly** | Real containers, including time and memory limits. The tests pass without running when there is no Docker | Windows |
| Web interface | **Partly** | 44 unit tests, and 69 browser tests without a server in Chromium, Firefox and WebKit | Several people working at once |
| Python helpers (`security`, `rate_limit`, `sql_validator`) | **Partly** | Unit tests | Not connected to the server. `security` and `middleware` need FastAPI, which `pip install prismnote` does not add |
| Cloud warehouses, Kubernetes, storage | **No** | Only the shape of requests. The Redshift connector also ran a query on a PostgreSQL server | Real accounts |
| Released binaries | **Partly** | Started and ran a cell on macOS (both processors) and Ubuntu 24.04 (both processors) | Windows: only that it starts |
| Extras `sql`, `postgres`, `mysql`, `duckdb`, `cloud`, `spark` | **Partly** | A matching set of versions exists for Python 3.9 to 3.13 | The cloud and Spark packages in use |

Last checked: 2026-12-28.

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

## Accounts

By default there is no sign-in: whoever uses the computer uses PrismNote. To give people separate accounts, start it with `PRISMNOTE_REQUIRE_LOGIN=1`. The first account made is the administrator, who adds the others in Settings.

Notebooks belong to the account that made them. Databases, scheduled jobs and AI settings are shared. Accounts do not protect files: anyone who can run a cell can read what the PrismNote process can read, including other notebooks. See [SECURITY.md](https://github.com/Mullassery/PrismNote/blob/main/SECURITY.md).

## Configuration

Set AI providers and database connections in the app. For anything else, set environment variables before starting PrismNote; [`.env.example`](https://github.com/Mullassery/PrismNote/blob/main/.env.example) lists them. PrismNote does not read a `.env` file by itself.

Notebooks are stored in `~/.prismnote/notebooks` unless you set `PRISMNOTE_DIR`. A notebook opened from another folder is saved back to that folder.

Cloud warehouses (Snowflake, BigQuery, Redshift, Azure Synapse, Databricks, Athena, Presto and Trino) have connectors, but they have not been tested against real accounts.

## Development

```bash
cargo run                                     # server on http://localhost:8000
cd frontend && npm install && npm run dev     # interface on http://localhost:5173
```

## Documentation

- [docs/README.md](https://github.com/Mullassery/PrismNote/blob/main/docs/README.md) — documentation index
- [Getting Started](https://github.com/Mullassery/PrismNote/blob/main/docs/guides/GETTING_STARTED.md) · [Multi-Language Support](https://github.com/Mullassery/PrismNote/blob/main/docs/guides/MULTI_LANGUAGE_SUPPORT.md) · [Multi-Terminal](https://github.com/Mullassery/PrismNote/blob/main/docs/guides/MULTI_TERMINAL_GUIDE.md) · [Execution Backends](https://github.com/Mullassery/PrismNote/blob/main/docs/guides/EXECUTION_BACKENDS.md)
- [API Reference](https://github.com/Mullassery/PrismNote/blob/main/docs/reference/API_REFERENCE.md) · [Settings](https://github.com/Mullassery/PrismNote/blob/main/docs/reference/SETTINGS_REFERENCE.md) · [Security](https://github.com/Mullassery/PrismNote/blob/main/SECURITY.md)
- [docs/internal/ROADMAP_HONEST.md](https://github.com/Mullassery/PrismNote/blob/main/docs/internal/ROADMAP_HONEST.md) — open problems

## Contributing

See [CONTRIBUTING.md](https://github.com/Mullassery/PrismNote/blob/main/CONTRIBUTING.md) (dev setup, real test/lint commands) and [CODE_OF_CONDUCT.md](https://github.com/Mullassery/PrismNote/blob/main/CODE_OF_CONDUCT.md). Security issues: report via [SECURITY.md](https://github.com/Mullassery/PrismNote/blob/main/SECURITY.md), not public issues.

## Related projects

- [MudFish](https://github.com/Mullassery/MudFish) — Rust-native web crawling and intelligence engine; feed crawl results into notebooks and RAG pipelines
- [ClusterAudienceKit](https://github.com/Mullassery/ClusterAudienceKit) — RFM analysis, K-Means clustering, CLV, churn detection, and lookalikes for data science work
- [PyReverseETL](https://github.com/Mullassery/PyReverseETL) — quality-validated data activation with audit trail and lineage, a natural step after analysis
- [PyInferenceManager](https://github.com/Mullassery/PyInferenceManager) — multi-provider LLM inference executor, complements PrismNote's AI integration

[Browse all projects →](https://github.com/Mullassery)

## License

Apache License 2.0. See [LICENSE](https://github.com/Mullassery/PrismNote/blob/main/LICENSE) for the full terms.
