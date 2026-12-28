# Open problems

Checked against the code on 2026-12-28 (1.13.0). What was fixed is in the
[changelog](../../CHANGELOG.md).

## Security

- **`chrono`, used throughout the server, is no longer maintained.** No known
  vulnerability. See [SECURITY.md](../../SECURITY.md#dependencies).
- **Accounts do not isolate people.** Anyone who can run a cell can read every file
  PrismNote can.
- Whether every query PrismNote builds uses parameters has not been audited.

## Not built

- Hosting on a network, Docker image, Kubernetes. The root `Dockerfile` cannot be
  built: it copies files that do not exist.
- Fine-tuning beyond recording a job and listing RunPod machines.
- MongoDB. Sign-in through Azure AD, LDAP or other OAuth providers.
- MCP. `examples/mcp_*.py` import things that do not exist.
- Live collaboration in one notebook. Notebook version history.
- Backups to cloud storage on a schedule.

## API only, no screen

Cloud storage, GitHub sync, dbt, Airflow runs, Rill, comments, the Docker sandbox,
user groups and the audit log.

## Never tested for real

Claude, OpenAI, Tavily, Google sign-in, all cloud warehouses, Airflow and Rill.
Only stand-ins were used.

## Code nothing uses

Rust, never compiled: `connection_manager`, `display_settings`, `file_formats`,
`iceberg_engine`.

Rust, compiled but never called: `cell_executor`, `data_profiler`, `governance`,
`k8s_deployment`, `output_renderer`, `platform`, `rbac`, `realtime_collab`,
`scheduler`, `versioning`.

Interface, 23 files and about 7,000 lines: `api/client`, `lib/codeExecutor`,
`lib/codeTemplates`, `lib/mcpClient`, and in `components/`: `ConnectionStatus`,
`DataFormats`, `DatabaseConnector`, `DisplaySettings`, `DuckDBExplorer`,
`ErrorCard`, `ExecutionHistoryPanel`, `FileManager`, `GitHubSync`,
`LibrarySuggester`, `Modal`, `OutputCard`, `QueryBookmarksPanel`, `RillDashboard`,
`Sidebar`, `VariableInspector`, `common/Button`, `common/Card`, `common/Input`.

Python: `cli_workflow`, and all of `server_workflow` but link previews.
`python/pyproject.toml` is an old second copy that does not match the real one.

## Smaller things

- The interface keeps its state in two libraries (Redux Toolkit and zustand).
- 57 lint warnings, all advice from the React Compiler rules.
- The interface is about 6.6 MB of JavaScript, most of it the code editor.
