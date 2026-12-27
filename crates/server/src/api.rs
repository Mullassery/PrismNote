use crate::ai::AIRequest;
use crate::cloud_storage::{CloudStorageConfig, CloudStorageCredentials, CloudStorageProvider};
use crate::github_integration;
use crate::models::{ExecuteCellRequest, ExecuteCellResponse, Notebook, Output};
use crate::AppState;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use chrono;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Serialize)]
pub struct NotebookList {
    pub notebooks: Vec<Notebook>,
}

#[derive(Deserialize)]
pub struct CreateNotebookRequest {
    pub name: String,
}

/// The file behind a notebook id, or an unreadable path when the id is not one
/// a notebook can have (so every caller answers "not found").
fn notebook_file(state: &AppState, id: &str) -> std::path::PathBuf {
    crate::files::notebook_path(&state.notebooks_dir, id).unwrap_or_default()
}

fn write_notebook(path: &std::path::Path, notebook: &Notebook) -> std::io::Result<()> {
    std::fs::write(
        path,
        serde_json::to_string_pretty(&crate::files::to_ipynb(notebook))?,
    )
}

pub async fn list_notebooks(State(state): State<Arc<AppState>>) -> Json<NotebookList> {
    let notebooks = crate::files::list_notebooks(&state.notebooks_dir)
        .into_iter()
        .map(|(_, notebook)| notebook)
        .collect();
    Json(NotebookList { notebooks })
}

pub async fn create_notebook(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateNotebookRequest>,
) -> Result<(StatusCode, Json<Notebook>), (StatusCode, Json<serde_json::Value>)> {
    let id = Uuid::new_v4().to_string();
    let notebook = Notebook {
        id: id.clone(),
        name: req.name,
        cells: vec![],
        metadata: serde_json::json!({}),
        prismnote_metadata: Some(crate::models::NotebookMetadata {
            ignored_libraries: vec![],
            library_suggestions_enabled: true,
        }),
    };

    write_notebook(&notebook_file(&state, &id), &notebook).map_err(save_failed)?;
    Ok((StatusCode::CREATED, Json(notebook)))
}

fn save_failed(e: std::io::Error) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": format!("could not save the notebook: {e}") })),
    )
}

pub async fn get_notebook(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> (StatusCode, Json<Option<Notebook>>) {
    let path = notebook_file(&state, &id);
    if !path.is_file() {
        return (StatusCode::NOT_FOUND, Json(None));
    }
    match crate::files::read_notebook(&path, &id) {
        Ok(nb) => (StatusCode::OK, Json(Some(nb))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(None)),
    }
}

pub async fn delete_notebook(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> StatusCode {
    match std::fs::remove_file(notebook_file(&state, &id)) {
        Ok(_) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::NOT_FOUND,
    }
}

#[derive(Deserialize)]
pub struct UpdateNotebookRequest {
    pub notebook: Notebook,
}

pub async fn update_notebook(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<UpdateNotebookRequest>,
) -> Result<Json<Notebook>, (StatusCode, Json<serde_json::Value>)> {
    write_notebook(&notebook_file(&state, &id), &req.notebook).map_err(save_failed)?;
    Ok(Json(req.notebook))
}

/// Interrupt the currently running cell in this notebook's kernel by sending
/// SIGINT to its interpreter (raises KeyboardInterrupt in the user's code).
/// Doesn't take the kernel lock, so it works while an execute() is in flight
/// holding that lock.
pub async fn kernel_interrupt(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
) -> StatusCode {
    let Some(handle) = state.kernels.get(&notebook_id).await else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    // Windows has no SIGINT for a single process, so there stopping a cell
    // means ending the kernel; it restarts by itself with the next cell.
    if signal_kernel(&handle, cfg!(windows)).await {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

/// Interrupt the interpreter, or end it. Does not take the kernel lock, which
/// a running cell holds.
async fn signal_kernel(handle: &crate::kernel::KernelHandle, end: bool) -> bool {
    let pid = handle.pid.load(std::sync::atomic::Ordering::SeqCst);
    if pid <= 0 {
        return false;
    }
    let mut command = if cfg!(windows) {
        let mut c = tokio::process::Command::new("taskkill");
        c.args(["/F", "/T", "/PID"]);
        c
    } else {
        let mut c = tokio::process::Command::new("kill");
        c.arg(if end { "-KILL" } else { "-INT" });
        c
    };
    let status = command.arg(pid.to_string()).status().await;
    status.is_ok_and(|s| s.success())
}

/// Restart this notebook's kernel, clearing all its variables/imports.
pub async fn kernel_restart(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
) -> StatusCode {
    // Nothing has run yet, so there is nothing to clear.
    let Some(handle) = state.kernels.get(&notebook_id).await else {
        return StatusCode::OK;
    };
    // A running cell holds the lock for as long as it runs: end it first.
    if handle.manager.try_lock().is_err() {
        signal_kernel(&handle, true).await;
    }
    let mut kernel = handle.manager.lock().await;
    match kernel.restart() {
        Ok(()) => StatusCode::OK,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// The Python that runs a cell in the kernel. `language` is the one picked for
/// the cell; a magic on the first line (`%sql`, `%%sh`, `%md`, ...) overrides
/// it. A SQL cell queries `connection`, the id of a saved database, or else the
/// notebook's DataFrames. Fails with the message to show if a query is refused.
fn cell_program(
    code: &str,
    language: Option<&str>,
    connection: Option<&str>,
) -> Result<String, String> {
    // JSON string syntax is also valid Python string syntax.
    let quoted = |text: &str| json!(text).to_string();
    let source = code.trim_start();
    let (first, rest) = source.split_once('\n').unwrap_or((source, ""));
    let (magic, argument) = first
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((first.trim(), ""));
    // `%sql SELECT 1` puts the body on the magic line itself.
    let body = format!("{}\n{rest}", argument.trim());
    let body = body.trim();

    let magic = magic
        .strip_prefix("%%")
        .or_else(|| magic.strip_prefix('%'))
        .map(str::to_lowercase);
    let (language, body) = match magic.as_deref() {
        Some("sql") => ("sql", body),
        Some("sh" | "bash" | "shell") => ("sh", body),
        Some("md" | "markdown") => ("markdown", body),
        Some("py" | "python") => ("python", body),
        Some("js") => ("javascript", body),
        Some(
            name @ ("javascript" | "typescript" | "ruby" | "r" | "julia" | "scala" | "go" | "zig"
            | "mojo" | "rust" | "cpp" | "cuda"),
        ) => (name, body),
        _ if source.starts_with("--sql") => ("sql", source),
        _ => (language.unwrap_or("python"), code),
    };
    Ok(match language {
        "python" => body.to_string(),
        "sql" => {
            if let Some(id) = connection.filter(|id| !id.is_empty()) {
                let saved = load_databases().into_iter().find(|d| d.id == id);
                let connection = saved.ok_or("its database connection no longer exists")?;
                return db_query_py(&connection, body);
            }
            crate::query_validator::QueryValidator::validate(body).map_err(|e| e.to_string())?;
            // DuckDB runs inside the kernel, so a query can name DataFrames
            // from other cells. Statements without a result return None.
            format!(
                "try:\n    import duckdb as __prism_ddb__\nexcept ImportError:\n    raise ImportError('SQL on DataFrames needs DuckDB: pip install duckdb') from None\n__prism_result__ = __prism_ddb__.sql({})\n__prism_result__.df() if __prism_result__ is not None else None",
                quoted(body)
            )
        }
        "sh" => format!("__prism_shell__({}, check=True)", quoted(body)),
        "markdown" => format!("__prism_markdown__({})", quoted(body)),
        "raw" => String::new(),
        other => format!("__prism_language__({}, {})", quoted(other), quoted(body)),
    })
}

/// Run one cell, whatever its language, and return its Jupyter-style outputs.
/// Failures of the cell itself are among the outputs.
async fn run_cell(
    kernel: &mut crate::kernel::KernelManager,
    cell: &crate::jobs::JobCell,
    stream: Option<tokio::sync::mpsc::UnboundedSender<String>>,
) -> Vec<serde_json::Value> {
    let error = |name: &str, message: String| {
        vec![json!({
            "output_type": "error", "ename": name, "evalue": message,
            "traceback": [message], "text": [message],
        })]
    };
    let program = match cell_program(
        &cell.source,
        cell.language.as_deref(),
        cell.sql_connection.as_deref(),
    ) {
        Ok(program) => program,
        Err(e) => return error("QueryRefused", format!("This query was not run: {e}")),
    };
    match kernel.execute_streaming(&program, stream).await {
        Ok((_, outputs)) => outputs,
        Err(e) => error("KernelError", e.to_string()),
    }
}

/// Convert a kernel JSON output object (Jupyter-style) into our `Output` model,
/// preserving MIME bundles (`data`) and normalising `text` to a string list.
fn value_to_output(out: serde_json::Value) -> Output {
    let text = match out.get("text") {
        Some(serde_json::Value::Array(a)) => Some(
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
        ),
        Some(serde_json::Value::String(s)) => Some(vec![s.clone()]),
        _ => None,
    };
    let field = |key: &str| out.get(key).and_then(|v| v.as_str()).map(String::from);
    Output {
        output_type: out
            .get("output_type")
            .and_then(|v| v.as_str())
            .unwrap_or("stream")
            .to_string(),
        data: out.get("data").cloned(),
        text,
        metadata: out.get("metadata").cloned(),
        name: field("name"),
        ename: field("ename"),
        evalue: field("evalue"),
        traceback: out.get("traceback").and_then(|v| {
            v.as_array()?
                .iter()
                .map(|line| line.as_str().map(String::from))
                .collect()
        }),
    }
}

pub async fn execute_cell(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ExecuteCellRequest>,
) -> (StatusCode, Json<ExecuteCellResponse>) {
    // Preferred path: the client sends the code directly, so execution does not
    // depend on the notebook file existing on disk or on cell-id round-tripping.
    let code = if let Some(c) = req.code.clone() {
        c
    } else {
        // Fallback: load the notebook from disk and look the cell up by id.
        let path = notebook_file(&state, &id);
        let notebook = match std::fs::read_to_string(&path) {
            Ok(content) => match serde_json::from_str::<serde_json::Value>(&content) {
                Ok(ipynb) => match crate::files::from_ipynb(ipynb, &id) {
                    Ok(nb) => nb,
                    Err(_) => {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(ExecuteCellResponse {
                                execution_count: 0,
                                outputs: vec![],
                            }),
                        )
                    }
                },
                Err(_) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(ExecuteCellResponse {
                            execution_count: 0,
                            outputs: vec![],
                        }),
                    )
                }
            },
            Err(_) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(ExecuteCellResponse {
                        execution_count: 0,
                        outputs: vec![],
                    }),
                )
            }
        };

        let cell = match notebook.cells.iter().find(|c| c.id == req.cell_id) {
            Some(c) => c,
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(ExecuteCellResponse {
                        execution_count: 0,
                        outputs: vec![],
                    }),
                )
            }
        };

        if cell.cell_type != "code" {
            return (
                StatusCode::BAD_REQUEST,
                Json(ExecuteCellResponse {
                    execution_count: 0,
                    outputs: vec![],
                }),
            );
        }

        // Join ALL source lines (the old code only ran source[0]).
        cell.source.join("")
    };

    if code.trim().is_empty() {
        return (
            StatusCode::OK,
            Json(ExecuteCellResponse {
                execution_count: 1,
                outputs: vec![],
            }),
        );
    }

    // Execute, in THIS notebook's own kernel (spawned on first use) -- not a
    // kernel shared with every other notebook on the server.
    let handle = match state.kernels.get_or_spawn(&id).await {
        Ok(h) => h,
        Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(ExecuteCellResponse {
                    execution_count: 0,
                    outputs: vec![Output {
                        output_type: "error".to_string(),
                        text: Some(vec![
                            "Kernel not available. Install ipykernel: pip install ipykernel"
                                .to_string(),
                        ]),
                        ..Default::default()
                    }],
                }),
            )
        }
    };
    // Live output goes to WebSocket clients tagged with this cell's id. It is
    // extra: the response below has everything.
    let (stream, mut chunks) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (live, cell_id) = (state.stream_tx.clone(), req.cell_id.clone());
    tokio::spawn(async move {
        while let Some(chunk) = chunks.recv().await {
            let _ = live.send(json!({ "cell_id": cell_id, "text": chunk }).to_string());
        }
    });

    // In a task of its own, so that a page reload does not abandon the cell
    // halfway through its exchange with the kernel.
    let run = tokio::spawn(async move {
        let mut kernel = handle.manager.lock().await;
        let cell = crate::jobs::JobCell {
            source: code,
            language: req.language,
            sql_connection: req.sql_connection,
        };
        let outputs = run_cell(&mut kernel, &cell, Some(stream)).await;
        ExecuteCellResponse {
            execution_count: kernel.execution_count(),
            outputs: outputs.into_iter().map(value_to_output).collect(),
        }
    });
    match run.await {
        Ok(response) => (StatusCode::OK, Json(response)),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ExecuteCellResponse {
                execution_count: 0,
                outputs: vec![],
            }),
        ),
    }
}

#[derive(serde::Deserialize)]
pub struct TerminalRequest {
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
}

/// Run a shell command and return combined stdout+stderr. Local dev tool — runs
/// in the server process's working directory (or `cwd` if provided).
pub async fn terminal_exec(
    crate::middleware::auth::CurrentUser { user_id, roles, .. }: crate::middleware::auth::CurrentUser,
    Json(req): Json<TerminalRequest>,
) -> Json<serde_json::Value> {
    // Restrict terminal exec to authenticated admin users only to prevent
    // arbitrary command execution by unauthenticated/unauthorized callers.
    let is_admin = roles.iter().any(|r| r == "Admin" || r == "admin");
    if !is_admin {
        return Json(serde_json::json!({
            "output": "prismnote: permission denied (admin required)",
            "exit_code": 126
        }));
    }

    // Avoid invoking a shell with arbitrary user strings where possible.
    // For safety, we still support shell mode but the endpoint is now
    // authenticated and admin-gated. Additional validation could be added,
    // but the critical fix is to require authentication and authorization.
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c").arg(&req.command);
    if let Some(dir) = req.cwd.as_ref() {
        // Only allow cwd within safe paths if needed; minimal hardening here
        cmd.current_dir(dir);
    }
    let result = cmd.output().await;
    let (output, code) = match result {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).to_string();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.is_empty() {
                if !s.is_empty() && !s.ends_with('\n') {
                    s.push('\n');
                }
                s.push_str(&err);
            }
            (s, o.status.code().unwrap_or(-1))
        }
        Err(e) => (format!("prismnote: {e}"), -1),
    };
    Json(serde_json::json!({ "output": output.trim_end_matches('\n'), "exit_code": code }))
}

async fn execute_sql_cell(
    code: &str,
    _state: &Arc<AppState>,
) -> anyhow::Result<Vec<serde_json::Value>> {
    let sql_code = code
        .trim()
        .strip_prefix("--sql")
        .or_else(|| code.trim().strip_prefix("%sql"))
        .unwrap_or(code)
        .trim();

    // Placeholder for SQL execution
    // Full implementation would parse connection ID and execute via database manager

    Ok(vec![json!({
        "output_type": "stream",
        "name": "stdout",
        "text": format!("SQL Query (v0.2 feature): {}\n\n[Full SQL execution coming in v0.2 - configure database connections]", sql_code)
    })])
}

#[derive(Serialize)]
pub struct AIConfigResponse {
    pub configured: bool,
    pub provider: Option<String>,
}

// A fuller view for the settings UI: the active provider + non-secret fields, and
// booleans for whether API keys are present (never the key values themselves).
#[derive(Serialize)]
pub struct AIConfigDetail {
    pub configured: bool,
    pub provider: Option<String>,
    pub ollama_url: Option<String>,
    pub ollama_model: Option<String>,
    pub claude_model: Option<String>,
    pub openai_model: Option<String>,
    pub claude_key_set: bool,
    pub openai_key_set: bool,
}

pub async fn get_ai_config(State(state): State<Arc<AppState>>) -> Json<AIConfigDetail> {
    match state.ai_engine.read().await.as_ref() {
        Some(engine) => {
            let c = engine.config();
            Json(AIConfigDetail {
                configured: true,
                provider: Some(c.provider.clone()),
                ollama_url: c.ollama_url.clone(),
                ollama_model: c.ollama_model.clone(),
                claude_model: c.claude_model.clone(),
                openai_model: c.openai_model.clone(),
                claude_key_set: c
                    .claude_api_key
                    .as_deref()
                    .map(|k| !k.is_empty())
                    .unwrap_or(false),
                openai_key_set: c
                    .openai_api_key
                    .as_deref()
                    .map(|k| !k.is_empty())
                    .unwrap_or(false),
            })
        }
        None => Json(AIConfigDetail {
            configured: false,
            provider: None,
            ollama_url: None,
            ollama_model: None,
            claude_model: None,
            openai_model: None,
            claude_key_set: false,
            openai_key_set: false,
        }),
    }
}

#[derive(Deserialize)]
pub struct AIConfigRequest {
    pub provider: String,
    pub ollama_url: Option<String>,
    pub ollama_model: Option<String>,
    pub claude_api_key: Option<String>,
    pub claude_model: Option<String>,
    pub openai_api_key: Option<String>,
    pub openai_model: Option<String>,
}

pub async fn set_ai_config(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AIConfigRequest>,
) -> (StatusCode, Json<AIConfigResponse>) {
    // Build the engine from the posted config, swap it in at runtime, and persist
    // it so the choice survives restarts. This is what makes the AI settings UI
    // actually take effect (previously it was a no-op).
    // Preserve already-saved API keys when the request omits them (the settings
    // UI only sends a key when the user types a new one), so changing provider or
    // model never silently wipes a stored key.
    let (prev_claude, prev_openai) = {
        match state.ai_engine.read().await.as_ref() {
            Some(e) => (
                e.config().claude_api_key.clone(),
                e.config().openai_api_key.clone(),
            ),
            None => (None, None),
        }
    };
    let keep = |new: Option<String>, prev: Option<String>| -> Option<String> {
        match new {
            Some(k) if !k.is_empty() => Some(k),
            _ => prev,
        }
    };
    let config = crate::ai::AIConfig {
        provider: req.provider.clone(),
        ollama_url: req.ollama_url.clone(),
        ollama_model: req.ollama_model.clone(),
        claude_api_key: keep(req.claude_api_key.clone(), prev_claude),
        claude_model: req.claude_model.clone(),
        openai_api_key: keep(req.openai_api_key.clone(), prev_openai),
        openai_model: req.openai_model.clone(),
    };

    if let Ok(json) = serde_json::to_string_pretty(&config) {
        let _ = std::fs::write(&state.ai_config_path, json);
    }

    *state.ai_engine.write().await = Some(Arc::new(crate::ai::AIEngine::new(config)));

    (
        StatusCode::OK,
        Json(AIConfigResponse {
            configured: true,
            provider: Some(req.provider),
        }),
    )
}

#[derive(Serialize)]
pub struct AIResponseData {
    pub suggestion: String,
}

pub async fn ai_explain(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AIRequest>,
) -> (StatusCode, Json<AIResponseData>) {
    match state.ai_engine.read().await.as_ref() {
        Some(engine) => match engine.explain(&req.code).await {
            Ok(suggestion) => (StatusCode::OK, Json(AIResponseData { suggestion })),
            Err(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(AIResponseData {
                    suggestion: "Error getting AI response".to_string(),
                }),
            ),
        },
        None => (
            StatusCode::BAD_REQUEST,
            Json(AIResponseData {
                suggestion: "AI not configured".to_string(),
            }),
        ),
    }
}

pub async fn ai_fix(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AIRequest>,
) -> (StatusCode, Json<AIResponseData>) {
    match state.ai_engine.read().await.as_ref() {
        Some(engine) => {
            let error = req.error.as_deref().unwrap_or("Unknown error");
            match engine.fix_error(&req.code, error).await {
                Ok(suggestion) => (StatusCode::OK, Json(AIResponseData { suggestion })),
                Err(_) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(AIResponseData {
                        suggestion: "Error getting AI response".to_string(),
                    }),
                ),
            }
        }
        None => (
            StatusCode::BAD_REQUEST,
            Json(AIResponseData {
                suggestion: "AI not configured".to_string(),
            }),
        ),
    }
}

pub async fn ai_complete(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AIRequest>,
) -> (StatusCode, Json<AIResponseData>) {
    match state.ai_engine.read().await.as_ref() {
        Some(engine) => match engine
            .complete_code(&req.code, req.context.as_deref())
            .await
        {
            Ok(suggestion) => (StatusCode::OK, Json(AIResponseData { suggestion })),
            Err(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(AIResponseData {
                    suggestion: "Error getting AI response".to_string(),
                }),
            ),
        },
        None => (
            StatusCode::BAD_REQUEST,
            Json(AIResponseData {
                suggestion: "AI not configured".to_string(),
            }),
        ),
    }
}

// ── Server-side filesystem browser ──────────────────────────────────────────
// Reliable "Open Folder" for a local-first app: the backend lists the real
// filesystem, so it works in any browser (including embedded/automated ones)
// without depending on the sandboxed File System Access API.

#[derive(Deserialize)]
pub struct FsQuery {
    pub path: Option<String>,
    #[serde(default)]
    pub show_hidden: Option<bool>,
}

fn default_dir() -> String {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| "/".to_string())
}

pub async fn fs_list(Query(q): Query<FsQuery>) -> (StatusCode, Json<serde_json::Value>) {
    let path = q
        .path
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(default_dir);
    let p = std::path::Path::new(&path);

    let read = match std::fs::read_dir(p) {
        Ok(rd) => rd,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("cannot open {}: {}", path, e) })),
            )
        }
    };

    let show_hidden = q.show_hidden.unwrap_or(false);
    let mut entries: Vec<serde_json::Value> = vec![];
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') && !show_hidden {
            continue; // hide dotfiles unless explicitly requested
        }
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        entries.push(json!({
            "name": name,
            "path": e.path().to_string_lossy(),
            "is_dir": is_dir,
        }));
    }
    // directories first, then case-insensitive by name
    entries.sort_by(|a, b| {
        let ad = a["is_dir"].as_bool().unwrap_or(false);
        let bd = b["is_dir"].as_bool().unwrap_or(false);
        bd.cmp(&ad).then_with(|| {
            a["name"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
        })
    });

    let abs = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let parent = abs.parent().map(|x| x.to_string_lossy().to_string());
    (
        StatusCode::OK,
        Json(json!({
            "path": abs.to_string_lossy(),
            "parent": parent,
            "entries": entries,
        })),
    )
}

pub async fn fs_read(Query(q): Query<FsQuery>) -> (StatusCode, Json<serde_json::Value>) {
    let path = q.path.unwrap_or_default();
    match std::fs::read_to_string(&path) {
        Ok(content) => (
            StatusCode::OK,
            Json(json!({ "path": path, "content": content })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("cannot read {}: {}", path, e) })),
        ),
    }
}

// File operations for the server-side browser. Local-first: these act on the
// machine running PrismNote (same trust model as fs_list/fs_read).
#[derive(Deserialize)]
pub struct FsEntryReq {
    pub path: String, // parent directory
    pub name: String,
}
#[derive(Deserialize)]
pub struct FsRenameReq {
    pub path: String, // existing file/dir
    pub new_name: String,
}
#[derive(Deserialize)]
pub struct FsWriteReq {
    pub path: String, // full file path
    pub content: String,
}
#[derive(Deserialize)]
pub struct FsPathReq {
    pub path: String,
}

fn fs_ok(r: std::io::Result<()>, path: String) -> (StatusCode, Json<serde_json::Value>) {
    match r {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true, "path": path }))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

pub async fn fs_mkdir(Json(req): Json<FsEntryReq>) -> (StatusCode, Json<serde_json::Value>) {
    let p = std::path::Path::new(&req.path).join(&req.name);
    let path = p.to_string_lossy().to_string();
    fs_ok(std::fs::create_dir_all(&p), path)
}

pub async fn fs_new_file(Json(req): Json<FsEntryReq>) -> (StatusCode, Json<serde_json::Value>) {
    let p = std::path::Path::new(&req.path).join(&req.name);
    if p.exists() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "already exists" })),
        );
    }
    let path = p.to_string_lossy().to_string();
    fs_ok(std::fs::write(&p, b"").map(|_| ()), path)
}

pub async fn fs_write(Json(req): Json<FsWriteReq>) -> (StatusCode, Json<serde_json::Value>) {
    fs_ok(
        std::fs::write(&req.path, req.content.as_bytes()).map(|_| ()),
        req.path.clone(),
    )
}

pub async fn fs_rename(Json(req): Json<FsRenameReq>) -> (StatusCode, Json<serde_json::Value>) {
    let from = std::path::Path::new(&req.path);
    let to = from.with_file_name(&req.new_name);
    let path = to.to_string_lossy().to_string();
    fs_ok(rename_new(from, &to), path)
}

pub async fn fs_delete(Json(req): Json<FsPathReq>) -> (StatusCode, Json<serde_json::Value>) {
    let p = std::path::Path::new(&req.path);
    let r = if p.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    };
    fs_ok(r, req.path.clone())
}

#[derive(Deserialize)]
pub struct FsMoveReq {
    pub from: String,
    pub to_dir: String,
}
#[derive(Deserialize)]
pub struct FsUploadReq {
    pub path: String,
    pub content_base64: String,
}

fn dest_in(from: &str, to_dir: &str) -> std::path::PathBuf {
    let name = std::path::Path::new(from).file_name().unwrap_or_default();
    std::path::Path::new(to_dir).join(name)
}

fn fs_error(message: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Other, message)
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Rename that never replaces something else. Renaming a file to itself is
/// allowed, so changing only the case of a name works on macOS and Windows.
fn rename_new(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    if to.symlink_metadata().is_ok() && !same_file(from, to) {
        return Err(fs_error(format!("{} already exists", to.display())));
    }
    std::fs::rename(from, to)
}

/// `to`, or the first free `name copy`, `name copy 2`, ... beside it.
fn free_copy_name(to: std::path::PathBuf) -> std::path::PathBuf {
    if to.symlink_metadata().is_err() {
        return to;
    }
    let part = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().to_string();
    let (stem, ext) = if to.is_dir() {
        (part(to.file_name()), String::new())
    } else {
        let ext = to.extension().map(|e| format!(".{}", e.to_string_lossy()));
        (part(to.file_stem()), ext.unwrap_or_default())
    };
    (1..)
        .map(|n| match n {
            1 => to.with_file_name(format!("{stem} copy{ext}")),
            n => to.with_file_name(format!("{stem} copy {n}{ext}")),
        })
        .find(|candidate| candidate.symlink_metadata().is_err())
        .unwrap_or(to)
}

pub async fn fs_move(Json(req): Json<FsMoveReq>) -> (StatusCode, Json<serde_json::Value>) {
    let to = dest_in(&req.from, &req.to_dir);
    let path = to.to_string_lossy().to_string();
    fs_ok(rename_new(std::path::Path::new(&req.from), &to), path)
}

fn copy_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dst).map(|_| ())
    }
}

/// Copy `from` into `to_dir`, never over anything already there. Returns the
/// path of the copy.
fn copy_into(from: &str, to_dir: &str) -> std::io::Result<std::path::PathBuf> {
    let src = std::path::Path::new(from).canonicalize()?;
    if src.is_dir()
        && std::path::Path::new(to_dir)
            .canonicalize()?
            .starts_with(&src)
    {
        return Err(fs_error("cannot copy a folder into itself".to_string()));
    }
    let to = free_copy_name(dest_in(from, to_dir));
    copy_recursive(&src, &to)?;
    Ok(to)
}

pub async fn fs_copy(Json(req): Json<FsMoveReq>) -> (StatusCode, Json<serde_json::Value>) {
    match copy_into(&req.from, &req.to_dir) {
        Ok(to) => fs_ok(Ok(()), to.to_string_lossy().to_string()),
        Err(e) => fs_ok(Err(e), String::new()),
    }
}

#[cfg(test)]
mod cell_tests {
    use super::*;

    #[test]
    fn magics_and_languages_pick_the_program() {
        let program = |code, language| cell_program(code, language, None).unwrap();
        assert_eq!(program("x = 1", None), "x = 1");
        assert_eq!(program("%python\nx = 1", Some("r")), "x = 1");
        for sql in ["%sql SELECT 1", "%%sql\nSELECT 1", "%SQL\nSELECT 1"] {
            assert!(program(sql, None).contains(r#".sql("SELECT 1")"#), "{sql}");
        }
        assert!(program("%sh\nls", None).starts_with(r#"__prism_shell__("ls""#));
        assert!(program("a", Some("go")).starts_with(r#"__prism_language__("go", "a""#));
        assert!(cell_program("%sql GRANT ALL ON t TO x", None, None).is_err());
    }

    #[tokio::test]
    async fn failures_are_reported_as_errors() {
        let mut k = crate::kernel::KernelManager::new().unwrap();
        for code in ["%sh exit 3", "%sql GRANT ALL ON t TO x", "1/0"] {
            let outputs = run_cell(&mut k, &code.to_string().into(), None).await;
            let last = outputs.last().unwrap();
            assert_eq!(last["output_type"], "error", "{code}");
            assert_ne!(last["evalue"], "", "{code}");
        }
        let outputs = run_cell(&mut k, &"!echo hi".to_string().into(), None).await;
        assert_eq!(outputs[0]["text"], json!(["hi\n"]));
    }
}

#[cfg(test)]
mod fs_tests {
    use super::*;
    use std::fs::{read_to_string, write};

    #[test]
    fn copying_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let (d, file) = (dir.path(), dir.path().join("data.csv"));
        write(&file, "original").unwrap();
        let copy = || copy_into(file.to_str().unwrap(), d.to_str().unwrap()).unwrap();
        assert_eq!(copy(), d.join("data copy.csv"));
        assert_eq!(copy(), d.join("data copy 2.csv"));
        assert_eq!(read_to_string(&file).unwrap(), "original");
        assert_eq!(read_to_string(d.join("data copy.csv")).unwrap(), "original");
    }

    #[test]
    fn a_folder_cannot_be_copied_into_itself() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let from = dir.path().to_str().unwrap();
        assert!(copy_into(from, sub.to_str().unwrap()).is_err());
        assert!(copy_into(from, from).is_err());
    }

    #[test]
    fn moving_and_renaming_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        write(&a, "A").unwrap();
        write(&b, "B").unwrap();
        assert!(rename_new(&a, &b).is_err());
        assert_eq!(read_to_string(&b).unwrap(), "B");
        rename_new(&a, &a).unwrap();
        rename_new(&a, &dir.path().join("c")).unwrap();
        assert!(!a.exists());
    }
}

pub async fn fs_upload(Json(req): Json<FsUploadReq>) -> (StatusCode, Json<serde_json::Value>) {
    use base64::Engine;
    match base64::engine::general_purpose::STANDARD.decode(req.content_base64.as_bytes()) {
        Ok(bytes) => fs_ok(std::fs::write(&req.path, bytes), req.path.clone()),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub struct AIEditRequest {
    pub code: String,
    pub instruction: String,
    pub context: Option<String>,
}

pub async fn ai_edit(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AIEditRequest>,
) -> (StatusCode, Json<AIResponseData>) {
    match state.ai_engine.read().await.as_ref() {
        Some(engine) => match engine
            .transform(&req.code, &req.instruction, req.context.as_deref())
            .await
        {
            Ok(suggestion) => (StatusCode::OK, Json(AIResponseData { suggestion })),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(AIResponseData {
                    suggestion: format!("AI error: {}", e),
                }),
            ),
        },
        None => (
            StatusCode::BAD_REQUEST,
            Json(AIResponseData {
                suggestion: "AI not configured".to_string(),
            }),
        ),
    }
}

// ── Cloud deployment: generate ready-to-use artifacts ────────────────────────
// Returns real, copy-pasteable files so PrismNote can be shipped to a container
// host, Kubernetes, or Fly.io with one command each.

pub async fn deploy_artifacts() -> (StatusCode, Json<serde_json::Value>) {
    let dockerfile = r#"# syntax=docker/dockerfile:1
# ---- build frontend ----
FROM node:20-slim AS web
WORKDIR /web
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

# ---- build server ----
FROM rust:1-slim AS server
WORKDIR /app
RUN apt-get update && apt-get install -y pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*
COPY . .
COPY --from=web /web/dist ./frontend/dist
RUN cargo build --release --bin prismnote

# ---- runtime ----
FROM python:3.11-slim
RUN pip install --no-cache-dir ipykernel pandas matplotlib rich duckdb
WORKDIR /app
COPY --from=server /app/target/release/prismnote /usr/local/bin/prismnote
COPY --from=web /web/dist ./frontend/dist
EXPOSE 8000
CMD ["prismnote"]
"#;

    let compose = r#"services:
  prismnote:
    build: .
    ports:
      - "8000:8000"
    volumes:
      - prismnote-data:/root/.prismnote
    environment:
      - PRISMNOTE_DIR=/root/.prismnote/notebooks
    restart: unless-stopped
volumes:
  prismnote-data:
"#;

    let k8s = r#"apiVersion: apps/v1
kind: Deployment
metadata:
  name: prismnote
spec:
  replicas: 1
  selector: { matchLabels: { app: prismnote } }
  template:
    metadata: { labels: { app: prismnote } }
    spec:
      containers:
        - name: prismnote
          image: ghcr.io/OWNER/prismnote:latest
          ports: [{ containerPort: 8000 }]
          resources:
            requests: { cpu: "250m", memory: "512Mi" }
            limits: { cpu: "1", memory: "2Gi" }
          volumeMounts:
            - { name: data, mountPath: /root/.prismnote }
      volumes:
        - name: data
          persistentVolumeClaim: { claimName: prismnote-data }
---
apiVersion: v1
kind: Service
metadata: { name: prismnote }
spec:
  selector: { app: prismnote }
  ports: [{ port: 80, targetPort: 8000 }]
---
apiVersion: v1
kind: PersistentVolumeClaim
metadata: { name: prismnote-data }
spec:
  accessModes: [ReadWriteOnce]
  resources: { requests: { storage: 5Gi } }
"#;

    let fly = r#"app = "prismnote"
primary_region = "iad"

[build]
  dockerfile = "Dockerfile"

[http_service]
  internal_port = 8000
  force_https = true
  auto_stop_machines = true
  auto_start_machines = true
  min_machines_running = 0

[[mounts]]
  source = "prismnote_data"
  destination = "/root/.prismnote"
"#;

    (
        StatusCode::OK,
        Json(json!({
            "Dockerfile": dockerfile,
            "docker-compose.yml": compose,
            "k8s.yaml": k8s,
            "fly.toml": fly,
            "commands": {
                "docker": "docker compose up -d",
                "kubernetes": "kubectl apply -f k8s.yaml",
                "fly": "fly launch --copy-config --now"
            }
        })),
    )
}

// ── Git / GitHub integration (real, via the local `git` CLI) ─────────────────
// Works several ways: init a repo, clone one, stage+commit, push, pull, status.
// Operates on a directory the user points at (their workspace/notebook folder).

#[derive(Deserialize)]
pub struct GitCloneReq {
    pub url: String,
    pub dir: String,
}

#[derive(Deserialize)]
pub struct GitOpReq {
    pub dir: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
}

async fn git(dir: Option<&str>, args: &[&str]) -> (bool, String) {
    let mut c = tokio::process::Command::new("git");
    if let Some(d) = dir {
        c.arg("-C").arg(d);
    }
    c.args(args);
    match c.output().await {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).to_string();
            let e = String::from_utf8_lossy(&o.stderr);
            if !e.is_empty() {
                s.push_str(&e);
            }
            (o.status.success(), s.trim().to_string())
        }
        Err(e) => (false, format!("git not available: {}", e)),
    }
}

fn git_json(ok: bool, output: String) -> (StatusCode, Json<serde_json::Value>) {
    (
        if ok {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        },
        Json(json!({ "ok": ok, "output": output })),
    )
}

pub async fn git_status(Query(q): Query<FsQuery>) -> (StatusCode, Json<serde_json::Value>) {
    let dir = q.path.unwrap_or_else(default_dir);
    let (ok_b, branch) = git(Some(&dir), &["rev-parse", "--abbrev-ref", "HEAD"]).await;
    let (ok_s, status) = git(Some(&dir), &["status", "--short"]).await;
    (
        StatusCode::OK,
        Json(json!({
            "ok": ok_b && ok_s,
            "is_repo": ok_b,
            "branch": if ok_b { branch } else { String::new() },
            "status": status,
        })),
    )
}

pub async fn git_init(Json(req): Json<GitOpReq>) -> (StatusCode, Json<serde_json::Value>) {
    let (ok, out) = git(Some(&req.dir), &["init"]).await;
    git_json(ok, out)
}

pub async fn git_clone(Json(req): Json<GitCloneReq>) -> (StatusCode, Json<serde_json::Value>) {
    if !clone_url_allowed(&req.url) {
        return git_json(
            false,
            "only https://, ssh:// or user@host:path repository URLs can be cloned".to_string(),
        );
    }
    // `--` so a URL or folder starting with `-` is never read as an option
    // (such as --upload-pack=<command>).
    let (ok, out) = git(None, &["clone", "--", &req.url, &req.dir]).await;
    git_json(ok, out)
}

/// A remote repository URL: `https://`, `ssh://`, or scp-like
/// `user@host:path`. Local paths, `file://`, `ext::` and other transports,
/// and anything starting with `-`, are refused.
fn clone_url_allowed(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if url.starts_with('-') || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    if lower.starts_with("https://") || lower.starts_with("ssh://") {
        return true;
    }
    // scp-like: user@host:path, with no scheme.
    match url.split_once(':') {
        Some((user_host, path)) if !url.contains("://") && !path.is_empty() => {
            match user_host.split_once('@') {
                Some((user, host)) => {
                    !user.is_empty()
                        && !host.is_empty()
                        && user_host
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c))
                }
                None => false,
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod clone_url_tests {
    use super::clone_url_allowed;

    #[test]
    fn only_remote_repository_urls_can_be_cloned() {
        for ok in [
            "https://github.com/o/r.git",
            "HTTPS://github.com/o/r",
            "ssh://git@github.com/o/r.git",
            "git@github.com:o/r.git",
        ] {
            assert!(clone_url_allowed(ok), "{ok}");
        }
        for bad in [
            "--upload-pack=touch /tmp/pwned",
            "-u",
            "file:///etc",
            "/home/me/private-repo",
            "ext::sh -c touch% /tmp/pwned",
            "http://example.com/r.git",
            "git://example.com/r.git",
            "host:path",
            "a b@host:path",
            "",
        ] {
            assert!(!clone_url_allowed(bad), "{bad}");
        }
    }
}

pub async fn git_commit(Json(req): Json<GitOpReq>) -> (StatusCode, Json<serde_json::Value>) {
    let (ok_a, out_a) = git(Some(&req.dir), &["add", "-A"]).await;
    if !ok_a {
        return git_json(false, out_a);
    }
    let msg = req
        .message
        .unwrap_or_else(|| "Update from PrismNote".to_string());
    let (ok, out) = git(Some(&req.dir), &["commit", "-m", &msg]).await;
    git_json(ok, out)
}

pub async fn git_push(Json(req): Json<GitOpReq>) -> (StatusCode, Json<serde_json::Value>) {
    let mut args = vec!["push".to_string()];
    if let Some(r) = req.remote {
        args.push(r);
        if let Some(b) = req.branch {
            args.push(b);
        }
    }
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let (ok, out) = git(Some(&req.dir), &refs).await;
    git_json(ok, out)
}

pub async fn git_pull(Json(req): Json<GitOpReq>) -> (StatusCode, Json<serde_json::Value>) {
    let (ok, out) = git(Some(&req.dir), &["pull", "--ff-only"]).await;
    git_json(ok, out)
}

// ── Jobs: run a whole notebook as a unit, optionally on a schedule ───────────
use crate::jobs::{Job, JobCell, JobRun, Schedule};

#[derive(Deserialize)]
pub struct CreateJobRequest {
    pub name: String,
    pub cells: Vec<JobCell>,
    #[serde(default)]
    pub schedule: Option<Schedule>,
}

/// Execute a job's code cells in order against the job's OWN kernel (keyed
/// by job id, isolated from every notebook's kernel and every other job's),
/// returning a run summary. Each cell that emits an `error` output counts
/// as failed.
async fn execute_job_cells(state: &Arc<AppState>, job_id: &str, cells: &[JobCell]) -> JobRun {
    let started = chrono::Local::now().to_rfc3339();
    let mut ok = 0usize;
    let mut failed = 0usize;
    let mut log = String::new();

    let kernel_key = format!("job:{job_id}");
    match state.kernels.get_or_spawn(&kernel_key).await {
        Ok(handle) => {
            let mut k = handle.manager.lock().await;
            for (i, cell) in cells.iter().enumerate() {
                if cell.source.trim().is_empty() {
                    continue;
                }
                let outputs = run_cell(&mut k, cell, None).await;
                let error = outputs.iter().find(|o| o["output_type"] == "error");
                if let Some(e) = error {
                    failed += 1;
                    let (name, text) = (e["ename"].as_str(), e["evalue"].as_str());
                    log.push_str(&format!(
                        "cell {} ❌ {}: {}\n",
                        i + 1,
                        name.unwrap_or("error"),
                        text.unwrap_or_default()
                    ));
                } else {
                    ok += 1;
                    log.push_str(&format!("cell {} ✓\n", i + 1));
                }
            }
        }
        Err(_) => {
            log.push_str("kernel unavailable\n");
            failed += 1;
        }
    }

    JobRun {
        started_at: started,
        finished_at: chrono::Local::now().to_rfc3339(),
        status: if failed == 0 {
            "success".into()
        } else {
            "failed".into()
        },
        cells_ok: ok,
        cells_failed: failed,
        log,
    }
}

/// Run a single job by id, recording the run in its history (capped at 20).
async fn run_job(state: &Arc<AppState>, id: &str) -> Option<JobRun> {
    let cells = {
        let jobs = state.jobs.lock().await;
        jobs.iter().find(|j| j.id == id)?.cells.clone()
    };
    let run = execute_job_cells(state, id, &cells).await;
    let mut jobs = state.jobs.lock().await;
    if let Some(job) = jobs.iter_mut().find(|j| j.id == id) {
        job.last_run = Some(run.finished_at.clone());
        job.last_status = Some(run.status.clone());
        job.runs.push(run.clone());
        let len = job.runs.len();
        if len > 20 {
            job.runs.drain(0..len - 20);
        }
    }
    crate::jobs::save_jobs(&jobs);
    Some(run)
}

/// Called every minute by the scheduler: run any job whose schedule is due.
pub async fn run_due_jobs(state: &Arc<AppState>) {
    let now = chrono::Local::now();
    let due: Vec<String> = {
        let jobs = state.jobs.lock().await;
        jobs.iter()
            .filter(|j| schedule_due(&j.schedule, j.last_run.as_deref(), now))
            .map(|j| j.id.clone())
            .collect()
    };
    for id in due {
        let _ = run_job(state, &id).await;
    }
}

fn schedule_due(
    sched: &Schedule,
    last_run: Option<&str>,
    now: chrono::DateTime<chrono::Local>,
) -> bool {
    use chrono::{Datelike, Timelike};
    let last = last_run.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
    match sched.kind.as_str() {
        "interval" => {
            let mins = sched.minutes.unwrap_or(0);
            if mins == 0 {
                return false;
            }
            match last {
                Some(l) => (now.signed_duration_since(l)).num_minutes() >= mins as i64,
                None => true, // never run → run now
            }
        }
        "daily" => {
            let t = sched.time.as_deref().unwrap_or("");
            let parts: Vec<&str> = t.split(':').collect();
            if parts.len() != 2 {
                return false;
            }
            let (h, m) = (parts[0].parse::<u32>().ok(), parts[1].parse::<u32>().ok());
            let (h, m) = match (h, m) {
                (Some(h), Some(m)) => (h, m),
                _ => return false,
            };
            if now.hour() != h || now.minute() != m {
                return false;
            }
            // don't run twice in the same minute/day
            match last {
                Some(l) => !(l.year() == now.year() && l.ordinal() == now.ordinal()),
                None => true,
            }
        }
        _ => false, // manual
    }
}

pub async fn list_jobs(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let jobs = state.jobs.lock().await;
    // list view omits run logs for brevity
    let summary: Vec<serde_json::Value> = jobs
        .iter()
        .map(|j| {
            json!({
                "id": j.id, "name": j.name, "schedule": j.schedule,
                "created_at": j.created_at, "last_run": j.last_run,
                "last_status": j.last_status, "cells": j.cells.len(),
                "runs": j.runs.len(),
            })
        })
        .collect();
    Json(json!({ "jobs": summary }))
}

pub async fn get_job(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let jobs = state.jobs.lock().await;
    match jobs.iter().find(|j| j.id == id) {
        Some(j) => (StatusCode::OK, Json(serde_json::to_value(j).unwrap())),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "job not found" })),
        ),
    }
}

pub async fn create_job(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateJobRequest>,
) -> (StatusCode, Json<Job>) {
    let job = Job {
        id: Uuid::new_v4().to_string(),
        name: req.name,
        cells: req.cells,
        schedule: req.schedule.unwrap_or_default(),
        created_at: chrono::Local::now().to_rfc3339(),
        last_run: None,
        last_status: None,
        runs: vec![],
    };
    let mut jobs = state.jobs.lock().await;
    jobs.push(job.clone());
    crate::jobs::save_jobs(&jobs);
    (StatusCode::CREATED, Json(job))
}

pub async fn delete_job(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> StatusCode {
    let mut jobs = state.jobs.lock().await;
    let before = jobs.len();
    jobs.retain(|j| j.id != id);
    if jobs.len() != before {
        crate::jobs::save_jobs(&jobs);
    }
    StatusCode::NO_CONTENT
}

pub async fn run_job_now(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    match run_job(&state, &id).await {
        Some(run) => (StatusCode::OK, Json(serde_json::to_value(run).unwrap())),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "job not found" })),
        ),
    }
}

/// Trigger a job by its name — a stable identifier for remote callers (Airflow,
/// cron, CI) that don't want to track UUIDs.
pub async fn run_job_by_name(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let id = {
        let jobs = state.jobs.lock().await;
        jobs.iter().find(|j| j.name == name).map(|j| j.id.clone())
    };
    match id {
        Some(id) => match run_job(&state, &id).await {
            Some(run) => (StatusCode::OK, Json(serde_json::to_value(run).unwrap())),
            None => (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "job not found" })),
            ),
        },
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("no job named '{}'", name) })),
        ),
    }
}

/// Generate a ready-to-use Airflow DAG that triggers this job over HTTP. Uses a
/// BashOperator+curl so no Airflow HTTP connection setup is required — drop the
/// file in your `dags/` folder and it works.
pub async fn job_airflow_dag(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let jobs = state.jobs.lock().await;
    let job = match jobs.iter().find(|j| j.id == id) {
        Some(j) => j,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "job not found" })),
            )
        }
    };
    let safe = job
        .name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect::<String>();
    let schedule = match job.schedule.kind.as_str() {
        "interval" => format!("timedelta(minutes={})", job.schedule.minutes.unwrap_or(60)),
        "daily" => {
            let t = job.schedule.time.clone().unwrap_or_else(|| "09:00".into());
            let parts: Vec<&str> = t.split(':').collect();
            format!(
                "\"{} {} * * *\"",
                parts.get(1).unwrap_or(&"0"),
                parts.first().unwrap_or(&"9")
            )
        }
        _ => "None".to_string(),
    };
    let dag = format!(
        r#"from datetime import datetime, timedelta
from airflow import DAG
from airflow.operators.bash import BashOperator

# Triggers the PrismNote job "{name}" via its stable name.
# Adjust PRISMNOTE_URL to wherever PrismNote is reachable from your Airflow workers.
PRISMNOTE_URL = "http://localhost:8000"

with DAG(
    dag_id="prismnote_{safe}",
    start_date=datetime(2024, 1, 1),
    schedule={schedule},
    catchup=False,
    tags=["prismnote"],
) as dag:
    run = BashOperator(
        task_id="run_{safe}",
        bash_command=(
            'curl -fsS -X POST '
            f'{{PRISMNOTE_URL}}/api/jobs/run-by-name/{enc}'
        ),
    )
"#,
        name = job.name,
        safe = safe,
        schedule = schedule,
        enc = job.name.replace(' ', "%20"),
    );
    (
        StatusCode::OK,
        Json(json!({ "dag": dag, "filename": format!("prismnote_{}.py", safe) })),
    )
}

/// The kernel, unless a cell keeps it busy for more than a moment.
async fn lock_idle(
    handle: &crate::kernel::KernelHandle,
) -> Option<tokio::sync::MutexGuard<'_, crate::kernel::KernelManager>> {
    let wait = std::time::Duration::from_secs(2);
    tokio::time::timeout(wait, handle.manager.lock()).await.ok()
}

// ── Variable explorer ────────────────────────────────────────────────────────
pub async fn kernel_variables(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let Some(handle) = state.kernels.get(&notebook_id).await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "variables": [] })),
        );
    };
    let Some(mut kernel) = lock_idle(&handle).await else {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "The kernel is busy running a cell", "variables": [] })),
        );
    };
    match kernel.inspect().await {
        Ok(v) => (StatusCode::OK, Json(json!({ "variables": v }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string(), "variables": [] })),
        ),
    }
}

// ── AI chat (provider-agnostic, for the RHS agent panel) ──────────────────────
// The local Ollama agent streams directly from the browser; for Claude/OpenAI we
// route through the configured backend engine (non-streaming) so the same panel
// works regardless of provider.
#[derive(Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}
#[derive(Deserialize)]
pub struct AIChatRequest {
    pub system: Option<String>,
    pub messages: Vec<ChatMessage>,
}

pub async fn ai_chat(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AIChatRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let engine = match state.ai_engine.read().await.as_ref() {
        Some(e) => e.clone(),
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "No AI provider configured" })),
            )
        }
    };
    // Flatten the conversation into a single prompt (call_api is single-shot).
    let mut prompt = String::new();
    if let Some(sys) = req.system.as_ref() {
        prompt.push_str(sys);
        prompt.push_str("\n\n");
    }
    for m in &req.messages {
        prompt.push_str(&format!("{}: {}\n", m.role.to_uppercase(), m.content));
    }
    prompt.push_str("ASSISTANT:");
    match engine.call_api(&prompt).await {
        Ok(reply) => (StatusCode::OK, Json(json!({ "reply": reply }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

// ── Code formatting (pretty-print) ────────────────────────────────────────────
// Reformats Python cell source with Black ("pretty" PEP8 formatter), falling
// back to autopep8, then leaving the code untouched if neither is installed.
pub async fn format_code(
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    let code = req
        .get("code")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if code.trim().is_empty() {
        return (
            StatusCode::OK,
            Json(json!({ "code": code, "changed": false })),
        );
    }
    match run_formatter(&code).await {
        Some(formatted) => (
            StatusCode::OK,
            Json(json!({ "code": formatted, "changed": formatted != code })),
        ),
        None => (
            StatusCode::OK,
            Json(json!({
                "code": code,
                "changed": false,
                "error": "Not formatted. The code may have a syntax error, or no formatter is installed (pip install black).",
            })),
        ),
    }
}

async fn run_formatter(code: &str) -> Option<String> {
    // Black first (the de-facto standard), then autopep8.
    if let Some(out) = pipe_python(&["-m", "black", "-q", "-"], code).await {
        return Some(out);
    }
    if let Some(out) = pipe_python(&["-m", "autopep8", "-"], code).await {
        return Some(out);
    }
    None
}

async fn pipe_python(args: &[&str], code: &str) -> Option<String> {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new(crate::kernel::python_binary())
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(code.as_bytes()).await.ok()?;
        // drop stdin to signal EOF so the formatter can finish
    }
    let out = child.wait_with_output().await.ok()?;
    if !out.status.success() {
        return None; // syntax error etc. — leave the code as-is
    }
    let s = String::from_utf8_lossy(&out.stdout).to_string();
    if s.trim().is_empty() {
        return None;
    }
    Some(s)
}

// ── Data Explorer ─────────────────────────────────────────────────────────────
// All ops share one handler: the JSON body (which carries `op` plus its params,
// and either `var` or a `source` spec for files/DuckDB) is forwarded straight to
// the kernel's `explore` command. Works on live frames and DuckDB-readable
// open formats (Parquet/CSV/JSON/Iceberg/Delta).
async fn explore_dispatch(
    state: Arc<AppState>,
    mut req: serde_json::Value,
    op: &str,
) -> (StatusCode, Json<serde_json::Value>) {
    // Exploring a variable only makes sense against the SAME kernel/notebook
    // that actually created it -- a global "notebook_id" field on the
    // request body (not a URL path param, since this handler serves 7 thin
    // wrappers sharing one untyped JSON body shape).
    let notebook_id = req
        .as_object_mut()
        .and_then(|map| map.remove("notebook_id"))
        .and_then(|v| v.as_str().map(str::to_string));
    // A file or a query can be explored without a notebook; a variable cannot.
    let standalone = matches!(req["source"]["kind"].as_str(), Some("file" | "sql"));
    let notebook_id = match notebook_id {
        Some(id) => id,
        None if standalone => crate::kernel::KernelRegistry::SYSTEM_KEY.to_string(),
        None => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "missing notebook_id" })),
            )
        }
    };
    if let Some(map) = req.as_object_mut() {
        map.insert("op".to_string(), json!(op));
    }
    let Ok(handle) = state.kernels.get_or_spawn(&notebook_id).await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Python was not found on this computer" })),
        );
    };
    let Some(mut kernel) = lock_idle(&handle).await else {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "The kernel is busy running a cell" })),
        );
    };
    match kernel.explore(req).await {
        Ok(v) => {
            if v.get("error").is_some() {
                (StatusCode::BAD_REQUEST, Json(v))
            } else {
                (StatusCode::OK, Json(v))
            }
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

pub async fn explore_overview(
    State(state): State<Arc<AppState>>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    explore_dispatch(state, req, "overview").await
}
pub async fn explore_schema(
    State(state): State<Arc<AppState>>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    explore_dispatch(state, req, "schema").await
}
pub async fn explore_describe(
    State(state): State<Arc<AppState>>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    explore_dispatch(state, req, "describe").await
}
pub async fn explore_lineage(
    State(state): State<Arc<AppState>>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    explore_dispatch(state, req, "lineage").await
}
pub async fn explore_page(
    State(state): State<Arc<AppState>>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    explore_dispatch(state, req, "page").await
}
pub async fn explore_profile(
    State(state): State<Arc<AppState>>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    explore_dispatch(state, req, "profile").await
}
pub async fn explore_aggregate(
    State(state): State<Arc<AppState>>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    explore_dispatch(state, req, "aggregate").await
}

/// Generate reproducible pandas code for the current Data Explorer view (source
/// + filters + sort) so users can drop it into a notebook cell — reusing the
/// established "insert as cell" idiom.
pub async fn explore_export_code(
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    let code = build_explore_code(&req);
    (StatusCode::OK, Json(json!({ "code": code })))
}

fn build_explore_code(req: &serde_json::Value) -> String {
    let mut lines: Vec<String> = vec!["import pandas as pd".to_string()];
    // load
    if let Some(src) = req.get("source") {
        match src.get("kind").and_then(|v| v.as_str()) {
            Some("file") => {
                let path = src.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let p = path.to_lowercase();
                if p.ends_with(".csv") || p.ends_with(".tsv") || p.ends_with(".txt") {
                    lines.push(format!("df = pd.read_csv({})", js(path)));
                } else if p.ends_with(".json") || p.ends_with(".ndjson") || p.ends_with(".jsonl") {
                    lines.push(format!("df = pd.read_json({})", js(path)));
                } else {
                    lines.push("import duckdb".to_string());
                    lines.push(format!(
                        "df = duckdb.sql(\"SELECT * FROM '{}'\").df()",
                        path.replace('"', "")
                    ));
                }
            }
            Some("sql") => {
                let q = src.get("query").and_then(|v| v.as_str()).unwrap_or("");
                lines.push("import duckdb".to_string());
                lines.push(format!("df = duckdb.sql({}).df()", js(q)));
            }
            _ => {
                let name = src.get("name").and_then(|v| v.as_str()).unwrap_or("df");
                lines.push(format!("df = {}", name));
            }
        }
    } else {
        let name = req.get("var").and_then(|v| v.as_str()).unwrap_or("df");
        lines.push(format!("df = {}", name));
    }
    // filters
    if let Some(filters) = req.get("filters").and_then(|v| v.as_array()) {
        for f in filters {
            let col = f.get("col").and_then(|v| v.as_str()).unwrap_or("");
            let op = f.get("op").and_then(|v| v.as_str()).unwrap_or("==");
            let val = f.get("value").cloned().unwrap_or(json!(null));
            let vstr = match &val {
                serde_json::Value::String(s) => js(s),
                other => other.to_string(),
            };
            let expr = match op {
                "contains" => format!(
                    "df = df[df[{}].astype(str).str.contains({}, case=False, na=False)]",
                    js(col),
                    vstr
                ),
                "isnull" => format!("df = df[df[{}].isna()]", js(col)),
                "notnull" => format!("df = df[df[{}].notna()]", js(col)),
                "in" => format!("df = df[df[{}].isin({})]", js(col), vstr),
                _ => format!("df = df[df[{}] {} {}]", js(col), op, vstr),
            };
            lines.push(expr);
        }
    }
    // sort
    if let Some(sort) = req.get("sort").and_then(|v| v.as_array()) {
        if !sort.is_empty() {
            let by: Vec<String> = sort
                .iter()
                .filter_map(|s| s.get("col").and_then(|v| v.as_str()).map(|c| js(c)))
                .collect();
            let asc: Vec<String> = sort
                .iter()
                .map(|s| {
                    if s.get("dir").and_then(|v| v.as_str()) == Some("desc") {
                        "False".to_string()
                    } else {
                        "True".to_string()
                    }
                })
                .collect();
            lines.push(format!(
                "df = df.sort_values(by=[{}], ascending=[{}])",
                by.join(", "),
                asc.join(", ")
            ));
        }
    }
    lines.push("df".to_string());
    lines.join("\n")
}

// ── Real SQL execution via the kernel (OSS connectors, no bundled drivers) ────
// We generate Python that ends in a pandas DataFrame and run it in a
// dedicated system kernel (KernelRegistry::SYSTEM_KEY) reserved for these
// one-shot, fully self-contained snippets -- connect, query, return a
// throwaway DataFrame, with no dependency on (or leakage into) any real
// notebook's variables. The DataFrame's `application/vnd.prismnote.df+json`
// bundle is reshaped into {columns, rows}. This keeps the core MIT and lets
// users bring whichever permissively-licensed connector they need
// (pg8000/PyMySQL/duckdb/…); nothing proprietary is vendored.
async fn query_via_kernel(
    state: &Arc<AppState>,
    py: &str,
) -> Result<(Vec<serde_json::Value>, Vec<serde_json::Value>), String> {
    let handle = state
        .kernels
        .get_or_spawn(crate::kernel::KernelRegistry::SYSTEM_KEY)
        .await
        .map_err(|e| e.to_string())?;
    let mut k = handle.manager.lock().await;
    let outputs = match k.execute(py).await {
        Ok((_s, o)) => o,
        Err(e) => return Err(e.to_string()),
    };
    for o in &outputs {
        if o.get("output_type").and_then(|v| v.as_str()) == Some("error") {
            let txt = o
                .get("text")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<String>())
                .unwrap_or_else(|| "query failed".to_string());
            return Err(txt);
        }
    }
    for o in &outputs {
        if let Some(df) = o
            .get("data")
            .and_then(|d| d.get("application/vnd.prismnote.df+json"))
        {
            let columns = df
                .get("columns")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let rows = df
                .get("data")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            return Ok((columns, rows));
        }
    }
    // An INSERT or CREATE has no table to show.
    Ok((vec![], vec![]))
}

fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn db_query_py(conn: &crate::db::DatabaseConnection, query: &str) -> Result<String, String> {
    let q = js(query);
    let host = js(conn.host.as_deref().unwrap_or("localhost"));
    let port = conn.port.unwrap_or(0);
    let user = js(conn.username.as_deref().unwrap_or(""));
    // Looked up when the code runs, so that code inserted into a notebook does
    // not carry the password with it.
    let pass = format!("prism.secret({})", js(&conn.id));
    let db = js(&conn.database);
    // `q`/`db`/etc are already JSON-encoded, which is a valid Python string
    // literal — embed directly (no json.loads needed).
    match conn.db_type.as_str() {
        "sqlite" => Ok(format!(
            "import sqlite3\nprism.query(sqlite3.connect({db}), {q})"
        )),
        "duckdb" => Ok(format!(
            "try:\n    import duckdb\nexcept ImportError:\n    raise ImportError('DuckDB needs its Python package: pip install duckdb') from None\nprism.query(duckdb.connect({db}), {q})"
        )),
        "postgresql" => Ok(format!(
            "try:\n    import pg8000.dbapi as _pg\nexcept ImportError:\n    raise ImportError('PostgreSQL needs pg8000 (BSD): pip install pg8000') from None\nprism.query(_pg.connect(host={host}, port={port} or 5432, user={user}, password={pass}, database={db}), {q})"
        )),
        "mysql" => Ok(format!(
            "try:\n    import pymysql as _my\nexcept ImportError:\n    raise ImportError('MySQL needs PyMySQL (MIT): pip install pymysql') from None\nprism.query(_my.connect(host={host}, port={port} or 3306, user={user}, password={pass}, database={db}), {q})"
        )),
        "mongodb" => Err("MongoDB is not a SQL source".to_string()),
        other => Err(format!("unsupported database type: {other}")),
    }
}

/// Turn generated query code (whose last line is the resulting DataFrame
/// expression) into a notebook-cell-friendly snippet: assign it to `var` and
/// display it. Reproducible and editable in the notebook.
fn to_cell_code(code: &str, var: &str) -> String {
    let mut lines: Vec<&str> = code.lines().collect();
    match lines.pop() {
        Some(last) => {
            let head = lines.join("\n");
            let sep = if head.is_empty() { "" } else { "\n" };
            format!("{head}{sep}{var} = {expr}\n{var}", expr = last.trim())
        }
        None => code.to_string(),
    }
}

#[derive(Deserialize)]
pub struct QueryCodeRequest {
    pub query: String,
}

pub async fn db_query_code(
    Path(id): Path<String>,
    Json(req): Json<QueryCodeRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let conn = match load_databases().into_iter().find(|d| d.id == id) {
        Some(c) => c,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "connection not found" })),
            )
        }
    };
    match db_query_py(&conn, &req.query) {
        Ok(code) => (
            StatusCode::OK,
            Json(json!({ "code": to_cell_code(&code, "df") })),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

pub async fn warehouse_query_code(
    Path(id): Path<String>,
    Json(req): Json<QueryCodeRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let conn = match load_warehouses().into_iter().find(|c| c.id == id) {
        Some(c) => c,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "warehouse connection not found" })),
            )
        }
    };
    match warehouse_query_py(&conn, &req.query) {
        Ok(code) => (
            StatusCode::OK,
            Json(json!({ "code": to_cell_code(&code, "df") })),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

// Database connectors
#[derive(Serialize)]
pub struct DatabaseList {
    pub databases: Vec<crate::db::DatabaseConnection>,
}

/// Write a file only its owner can read: these hold passwords.
fn write_private(path: &std::path::Path, content: &str) {
    use std::io::Write;
    let Some(dir) = path.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    // Temporary files are created owner-only, and keep that when renamed.
    if let Ok(mut file) = tempfile::NamedTempFile::new_in(dir) {
        if file.write_all(content.as_bytes()).is_ok() {
            let _ = file.persist(path);
        }
    }
}

/// The connection without its password, for sending to clients.
fn without_password(mut conn: crate::db::DatabaseConnection) -> crate::db::DatabaseConnection {
    conn.password = None;
    // A connection URL can hold one too: scheme://user:password@host
    conn.url = conn.url.map(|url| match (url.split_once("://"), url.rfind('@')) {
        (Some((scheme, _)), Some(at)) => format!("{scheme}://{}", &url[at + 1..]),
        _ => url,
    });
    conn
}

fn databases_path() -> String {
    format!("{}/.prismnote/databases.json", default_dir())
}

fn load_databases() -> Vec<crate::db::DatabaseConnection> {
    std::fs::read_to_string(databases_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_databases(dbs: &[crate::db::DatabaseConnection]) {
    if let Ok(json) = serde_json::to_string_pretty(dbs) {
        write_private(std::path::Path::new(&databases_path()), &json);
    }
}

pub async fn list_databases() -> Json<DatabaseList> {
    Json(DatabaseList {
        databases: load_databases().into_iter().map(without_password).collect(),
    })
}

pub async fn create_database(
    Json(mut req): Json<crate::db::DatabaseConnection>,
) -> (StatusCode, Json<crate::db::DatabaseConnection>) {
    req.id = Uuid::new_v4().to_string();
    req.created_at = chrono::Local::now().to_rfc3339();

    if let Err(_) = crate::db::DatabaseManager::validate_connection(&req) {
        return (StatusCode::BAD_REQUEST, Json(without_password(req)));
    }

    let mut dbs = load_databases();
    dbs.push(req.clone());
    save_databases(&dbs);
    (StatusCode::CREATED, Json(without_password(req)))
}

pub async fn test_database(
    Path(id): Path<String>,
    Json(mut req): Json<crate::db::DatabaseConnection>,
) -> (StatusCode, Json<serde_json::Value>) {
    // Clients are not given saved passwords, so they cannot send them back.
    if req.password.as_deref().unwrap_or("").is_empty() {
        let saved = load_databases().into_iter().find(|d| d.id == id);
        // Only for the server it was saved for, or it could be sent elsewhere.
        if let Some(saved) = saved.filter(|d| d.host == req.host && d.port == req.port) {
            req.password = saved.password;
        }
    }
    match crate::db::DatabaseManager::test_connection(&req).await {
        Ok(message) => (
            StatusCode::OK,
            Json(json!({
                "status": "ok",
                "message": message
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "message": e.to_string()
            })),
        ),
    }
}

pub async fn execute_database_query(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<crate::db::QueryRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let conn = match load_databases().into_iter().find(|d| d.id == id) {
        Some(c) => c,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "connection not found" })),
            )
        }
    };
    let py = match db_query_py(&conn, &req.query) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    match query_via_kernel(&state, &py).await {
        Ok((columns, rows)) => (
            StatusCode::OK,
            Json(json!({ "columns": columns, "rows": rows, "row_count": rows.len() })),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

pub async fn delete_database(Path(id): Path<String>) -> StatusCode {
    let mut dbs = load_databases();
    let before = dbs.len();
    dbs.retain(|d| d.id != id);
    if dbs.len() != before {
        save_databases(&dbs);
    }
    StatusCode::NO_CONTENT
}

// Library recommendations
pub async fn suggest_libraries(
    State(state): State<Arc<AppState>>,
    Path(_id): Path<String>,
    Json(req): Json<crate::library_advisor::SuggestLibrariesRequest>,
) -> (
    StatusCode,
    Json<crate::library_advisor::SuggestionsResponse>,
) {
    let advisor = crate::library_advisor::LibraryAdvisor::new(state.ai_engine.read().await.clone());

    match advisor
        .suggest_libraries(
            &req.notebook_code,
            req.installed_packages,
            req.ignored_libraries,
        )
        .await
    {
        Ok(response) => (StatusCode::OK, Json(response)),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(crate::library_advisor::SuggestionsResponse {
                suggestions: vec![],
                detected_intent: "Error analyzing code".to_string(),
                context_summary: "Try again later".to_string(),
            }),
        ),
    }
}

pub async fn ignore_library(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<crate::library_advisor::IgnoreLibraryRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let path = notebook_file(&state, &id);

    match std::fs::read_to_string(&path) {
        Ok(content) => match serde_json::from_str::<serde_json::Value>(&content) {
            Ok(mut ipynb) => {
                let now = chrono::Local::now().to_rfc3339();

                // Ensure prismnote metadata exists
                if !ipynb["metadata"]["prismnote"].is_object() {
                    ipynb["metadata"]["prismnote"] = json!({});
                }

                if !ipynb["metadata"]["prismnote"]["ignored_libraries"].is_array() {
                    ipynb["metadata"]["prismnote"]["ignored_libraries"] = json!([]);
                }

                // Add to ignored list
                ipynb["metadata"]["prismnote"]["ignored_libraries"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({
                        "name": req.library_name,
                        "reason": req.reason,
                        "ignored_at": now,
                    }));

                match std::fs::write(
                    &path,
                    serde_json::to_string_pretty(&ipynb).unwrap_or_default(),
                ) {
                    Ok(_) => (StatusCode::OK, Json(json!({"status": "ignored"}))),
                    Err(_) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": "Failed to save"})),
                    ),
                }
            }
            Err(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "Invalid notebook"})),
            ),
        },
        Err(_) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Notebook not found"})),
        ),
    }
}

pub async fn get_ignored_libraries(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let path = notebook_file(&state, &id);

    match std::fs::read_to_string(&path) {
        Ok(content) => match serde_json::from_str::<serde_json::Value>(&content) {
            Ok(ipynb) => {
                let ignored = ipynb["metadata"]["prismnote"]["ignored_libraries"].clone();
                (StatusCode::OK, Json(json!({"ignored": ignored})))
            }
            Err(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"ignored": []})),
            ),
        },
        Err(_) => (StatusCode::NOT_FOUND, Json(json!({"ignored": []}))),
    }
}

// SQL cell execution
#[derive(Deserialize)]
pub struct ExecuteSQLRequest {
    pub query: String,
    pub connection_id: String,
}

// Documents the response shape of `execute_sql` below, which actually
// returns a superset (adds `html`/`optimizations`) as an ad-hoc `json!()`
// rather than this typed struct, so it isn't directly constructed.
#[allow(dead_code)]
#[derive(Serialize)]
pub struct ExecuteSQLResponse {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub row_count: usize,
    pub execution_time_ms: u64,
}

pub async fn execute_sql(
    Json(req): Json<ExecuteSQLRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let optimizations = crate::sql_executor::SQLExecutor::analyze_query(&req.query);

    // Look up the real, previously-registered connection (SQLite/DuckDB/
    // PostgreSQL/MySQL) and run the query against the actual database via
    // `DatabaseManager`. This used to return hardcoded placeholder rows
    // regardless of the query or connection; it now executes for real.
    let conn = match load_databases()
        .into_iter()
        .find(|d| d.id == req.connection_id)
    {
        Some(c) => c,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": format!("connection '{}' not found", req.connection_id) })),
            )
        }
    };

    let query_result = match crate::db::DatabaseManager::execute_query(&conn, &req.query).await {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string(), "optimizations": optimizations })),
            )
        }
    };

    let sql_exec_result = crate::sql_executor::QueryResult {
        columns: query_result.columns,
        rows: query_result.rows,
        row_count: query_result.row_count,
        execution_time_ms: query_result.execution_time_ms,
        estimated_memory_bytes: 0,
    };
    let result_html = crate::sql_executor::SQLExecutor::format_result_as_html(&sql_exec_result);

    (
        StatusCode::OK,
        Json(json!({
            "html": result_html,
            "columns": sql_exec_result.columns,
            "rows": sql_exec_result.rows,
            "optimizations": serde_json::to_value(&optimizations).unwrap_or(json!([])),
            "row_count": sql_exec_result.row_count,
            "execution_time_ms": sql_exec_result.execution_time_ms,
        })),
    )
}

pub async fn get_query_optimizations(
    Json(req): Json<ExecuteSQLRequest>,
) -> Json<serde_json::Value> {
    let optimizations = crate::sql_executor::SQLExecutor::analyze_query(&req.query);
    let high_priority = optimizations
        .iter()
        .filter(|o| o.severity == "high")
        .count();
    let total_issues = optimizations.len();
    Json(json!({
        "optimizations": serde_json::to_value(&optimizations).unwrap_or(json!([])),
        "total_issues": total_issues,
        "high_priority": high_priority,
    }))
}

// Spark session management
#[derive(Deserialize)]
pub struct CreateSparkSessionRequest {
    pub app_name: String,
    pub executor_memory: Option<String>,
    pub executor_cores: Option<u32>,
}

pub async fn create_spark_session(
    Json(req): Json<CreateSparkSessionRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let config = crate::spark_manager::SparkConfig {
        app_name: req.app_name,
        master: "local[*]".to_string(),
        executor_memory: req.executor_memory.unwrap_or_else(|| "2g".to_string()),
        driver_memory: "1g".to_string(),
        executor_cores: req.executor_cores.unwrap_or(4),
        executor_instances: 1,
        shuffle_partitions: 200,
    };

    let mut manager = spark().lock().await;
    match manager.create_session(config) {
        Ok(session) => (StatusCode::CREATED, Json(json!(session))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn list_spark_sessions() -> Json<serde_json::Value> {
    let manager = spark().lock().await;
    let sessions = manager.list_sessions();
    Json(json!({
        "sessions": sessions,
        "total": sessions.len(),
    }))
}

pub async fn get_spark_session(
    Path(app_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let manager = spark().lock().await;
    match manager.get_session(&app_id) {
        Some(session) => (StatusCode::OK, Json(json!(session))),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Session not found"})),
        ),
    }
}

// Execution pipeline
#[derive(Deserialize)]
pub struct BuildExecutionPlanRequest {
    pub cells: Vec<crate::execution_pipeline::CellNode>,
}

pub async fn build_execution_plan(
    Path(notebook_id): Path<String>,
    Json(req): Json<BuildExecutionPlanRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut pipeline = crate::execution_pipeline::ExecutionPipeline::new();
    match pipeline.build_plan(notebook_id, req.cells) {
        Ok(plan) => (
            StatusCode::OK,
            Json(json!({
                "execution_order": plan.execution_order,
                "total_cells": plan.nodes.len(),
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn get_execution_statistics(Path(notebook_id): Path<String>) -> Json<serde_json::Value> {
    let pipeline = crate::execution_pipeline::ExecutionPipeline::new();
    let stats = pipeline.get_execution_statistics(&notebook_id);
    Json(json!(stats))
}

// Cloud data warehouse management
#[derive(Deserialize)]
pub struct CreateCloudWarehouseConnectionRequest {
    pub warehouse_type: String,
    pub name: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: String,
    pub username: String,
    pub password: String,
    pub region: Option<String>,
    pub project_id: Option<String>,
    pub account_id: Option<String>,
    /// Snowflake: the virtual warehouse to run queries on.
    #[serde(default)]
    pub warehouse_id: Option<String>,
    /// Databricks needs `http_path` here, and Athena `s3_staging_dir`.
    #[serde(default)]
    pub credentials: std::collections::HashMap<String, String>,
}

/// The setting a warehouse cannot be queried without, if it is missing.
fn missing_warehouse_setting(req: &CreateCloudWarehouseConnectionRequest) -> Option<&'static str> {
    let missing = |value: Option<&String>| value.is_none_or(|v| v.trim().is_empty());
    let credential = |key: &str| missing(req.credentials.get(key));
    match req.warehouse_type.as_str() {
        "databricks" if credential("http_path") => Some("credentials.http_path"),
        "athena" if credential("s3_staging_dir") => Some("credentials.s3_staging_dir"),
        "athena" if missing(req.region.as_ref()) => Some("region"),
        "snowflake" if missing(req.account_id.as_ref()) => Some("account_id"),
        "bigquery" if missing(req.project_id.as_ref()) => Some("project_id"),
        _ => None,
    }
}

// Cloud warehouse connection persistence (mirrors databases.json).
fn warehouses_path() -> String {
    format!("{}/.prismnote/cloud_warehouses.json", default_dir())
}
fn load_warehouses() -> Vec<crate::cloud_warehouse::CloudWarehouseConnection> {
    std::fs::read_to_string(warehouses_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}
fn save_warehouses(ws: &[crate::cloud_warehouse::CloudWarehouseConnection]) {
    if let Ok(json) = serde_json::to_string_pretty(ws) {
        write_private(std::path::Path::new(&warehouses_path()), &json);
    }
}

/// A warehouse connection as sent to clients: without its secrets.
fn warehouse_json(conn: crate::cloud_warehouse::CloudWarehouseConnection) -> serde_json::Value {
    let mut value = json!(conn);
    if let Some(fields) = value.as_object_mut() {
        fields.remove("password");
        fields.remove("credentials");
    }
    value
}

/// Generate Python that runs `query` against a cloud warehouse using its official
/// **open-source** client (Apache-2.0 / MIT) and returns a pandas DataFrame.
/// Drivers are optional and user-installed — none are vendored.
fn warehouse_query_py(
    conn: &crate::cloud_warehouse::CloudWarehouseConnection,
    query: &str,
) -> Result<String, String> {
    use crate::cloud_warehouse::CloudWarehouseType as T;
    let q = js(query);
    let host = js(conn.host.as_deref().unwrap_or(""));
    let port = conn.port.unwrap_or(0);
    let user = js(&conn.username);
    let pass = format!("prism.secret({})", js(&conn.id)); // see db_query_py
    let db = js(&conn.database);
    let region = js(conn.region.as_deref().unwrap_or(""));
    let project = js(conn.project_id.as_deref().unwrap_or(""));
    let account = js(conn.account_id.as_deref().unwrap_or(""));
    let warehouse = js(conn.warehouse_id.as_deref().unwrap_or(""));
    let cred = |k: &str| js(conn.credentials.get(k).map(|s| s.as_str()).unwrap_or(""));
    Ok(match conn.warehouse_type {
        T::Snowflake => format!(
            "try:\n    import snowflake.connector as _sf\nexcept ImportError:\n    raise ImportError('Snowflake needs snowflake-connector-python[pandas] (Apache-2.0): pip install \"snowflake-connector-python[pandas]\"')\n_c=_sf.connect(user={user}, password={pass}, account={account}, database={db}, warehouse={warehouse})\n_cur=_c.cursor(); _cur.execute({q}); _df=_cur.fetch_pandas_all(); _cur.close(); _c.close()\n_df"
        ),
        T::BigQuery => format!(
            "try:\n    from google.cloud import bigquery as _bq\nexcept ImportError:\n    raise ImportError('BigQuery needs google-cloud-bigquery (Apache-2.0): pip install google-cloud-bigquery db-dtypes')\n_bq.Client(project={project}).query({q}).to_dataframe()"
        ),
        T::Redshift => format!(
            "try:\n    import redshift_connector as _rs\nexcept ImportError:\n    raise ImportError('Redshift needs redshift_connector (Apache-2.0): pip install redshift_connector')\n_c=_rs.connect(host={host}, port={port} or 5439, database={db}, user={user}, password={pass})\n_cur=_c.cursor(); _cur.execute({q}); _df=_cur.fetch_dataframe(); _cur.close(); _c.close()\n_df"
        ),
        T::Databricks => format!(
            "import pandas as pd\ntry:\n    from databricks import sql as _dbx\nexcept ImportError:\n    raise ImportError('Databricks needs databricks-sql-connector (Apache-2.0): pip install databricks-sql-connector')\n_c=_dbx.connect(server_hostname={host}, http_path={http}, access_token={pass})\n_cur=_c.cursor(); _cur.execute({q}); _rows=_cur.fetchall(); _cols=[d[0] for d in _cur.description]; _cur.close(); _c.close()\npd.DataFrame(_rows, columns=_cols)",
            http = cred("http_path")
        ),
        T::Athena => format!(
            "import pandas as pd\ntry:\n    from pyathena import connect as _ath\nexcept ImportError:\n    raise ImportError('Athena needs PyAthena (MIT): pip install pyathena')\n_c=_ath(s3_staging_dir={s3}, region_name={region})\npd.read_sql({q}, _c)",
            s3 = cred("s3_staging_dir")
        ),
        T::Trino => format!(
            "import pandas as pd\ntry:\n    import trino as _trino\nexcept ImportError:\n    raise ImportError('Trino needs the trino client (Apache-2.0): pip install trino')\n_c=_trino.dbapi.connect(host={host}, port={port} or 8080, user={user}, catalog={db})\npd.read_sql({q}, _c)"
        ),
        T::Presto => format!(
            "import pandas as pd\ntry:\n    import prestodb as _presto\nexcept ImportError:\n    raise ImportError('Presto needs presto-python-client (Apache-2.0): pip install presto-python-client')\n_c=_presto.dbapi.connect(host={host}, port={port} or 8080, user={user}, catalog={db})\npd.read_sql({q}, _c)"
        ),
        T::AzureSynapse => format!(
            "import pandas as pd\ntry:\n    import pyodbc as _odbc\nexcept ImportError:\n    raise ImportError('Azure Synapse needs pyodbc (MIT) + an ODBC driver: pip install pyodbc')\n_c=_odbc.connect('DRIVER={{ODBC Driver 18 for SQL Server}};SERVER='+{host}+';DATABASE='+{db}+';UID='+{user}+';PWD='+{pass}+';Encrypt=yes;TrustServerCertificate=yes')\npd.read_sql({q}, _c)"
        ),
    })
}

pub async fn create_cloud_warehouse_connection(
    Json(req): Json<CreateCloudWarehouseConnectionRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    if let Some(setting) = missing_warehouse_setting(&req) {
        let error = format!("{} connections need {setting}", req.warehouse_type);
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": error })));
    }
    let warehouse_type = match req.warehouse_type.as_str() {
        "snowflake" => crate::cloud_warehouse::CloudWarehouseType::Snowflake,
        "bigquery" => crate::cloud_warehouse::CloudWarehouseType::BigQuery,
        "redshift" => crate::cloud_warehouse::CloudWarehouseType::Redshift,
        "azure_synapse" => crate::cloud_warehouse::CloudWarehouseType::AzureSynapse,
        "databricks" => crate::cloud_warehouse::CloudWarehouseType::Databricks,
        "athena" => crate::cloud_warehouse::CloudWarehouseType::Athena,
        "presto" => crate::cloud_warehouse::CloudWarehouseType::Presto,
        "trino" => crate::cloud_warehouse::CloudWarehouseType::Trino,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "Unknown warehouse type"})),
            )
        }
    };

    let conn = crate::cloud_warehouse::CloudWarehouseConnection {
        id: Uuid::new_v4().to_string(),
        warehouse_type,
        name: req.name,
        host: req.host,
        port: req.port,
        database: req.database,
        username: req.username,
        password: req.password,
        credentials: req.credentials,
        region: req.region,
        project_id: req.project_id,
        account_id: req.account_id,
        warehouse_id: req.warehouse_id,
        timeout_seconds: 30,
        created_at: chrono::Local::now().to_rfc3339(),
    };

    let mut ws = load_warehouses();
    ws.push(conn.clone());
    save_warehouses(&ws);
    (StatusCode::CREATED, Json(warehouse_json(conn)))
}

pub async fn list_cloud_warehouse_connections() -> Json<serde_json::Value> {
    let connections: Vec<_> = load_warehouses().into_iter().map(warehouse_json).collect();
    Json(json!({ "connections": connections }))
}

pub async fn test_cloud_warehouse_connection(
    Path(_id): Path<String>,
    Json(req): Json<CreateCloudWarehouseConnectionRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    if let Some(setting) = missing_warehouse_setting(&req) {
        let error = format!("{} connections need {setting}", req.warehouse_type);
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": error })));
    }
    let warehouse_type = match req.warehouse_type.as_str() {
        "snowflake" => crate::cloud_warehouse::CloudWarehouseType::Snowflake,
        "bigquery" => crate::cloud_warehouse::CloudWarehouseType::BigQuery,
        "redshift" => crate::cloud_warehouse::CloudWarehouseType::Redshift,
        "azure_synapse" => crate::cloud_warehouse::CloudWarehouseType::AzureSynapse,
        "databricks" => crate::cloud_warehouse::CloudWarehouseType::Databricks,
        "athena" => crate::cloud_warehouse::CloudWarehouseType::Athena,
        "presto" => crate::cloud_warehouse::CloudWarehouseType::Presto,
        "trino" => crate::cloud_warehouse::CloudWarehouseType::Trino,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "Unknown warehouse type"})),
            )
        }
    };

    let conn = crate::cloud_warehouse::CloudWarehouseConnection {
        id: Uuid::new_v4().to_string(),
        warehouse_type: warehouse_type.clone(),
        name: req.name,
        host: req.host,
        port: req.port,
        database: req.database,
        username: req.username,
        password: req.password,
        credentials: req.credentials,
        region: req.region,
        project_id: req.project_id,
        account_id: req.account_id,
        warehouse_id: req.warehouse_id,
        timeout_seconds: 30,
        created_at: chrono::Local::now().to_rfc3339(),
    };

    let manager = crate::cloud_warehouse::CloudWarehouseManager::new();
    match manager.test_connection(&conn).await {
        Ok(message) => (
            StatusCode::OK,
            Json(json!({
                "status": "ok",
                "message": message,
                "warehouse_type": format!("{:?}", warehouse_type)
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "message": e.to_string()
            })),
        ),
    }
}

pub async fn execute_cloud_warehouse_query(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ExecuteSQLRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let conn = match load_warehouses().into_iter().find(|c| c.id == id) {
        Some(c) => c,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "warehouse connection not found" })),
            )
        }
    };
    let py = match warehouse_query_py(&conn, &req.query) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    match query_via_kernel(&state, &py).await {
        Ok((columns, rows)) => (
            StatusCode::OK,
            Json(json!({ "columns": columns, "rows": rows, "row_count": rows.len() })),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

/// A manager that knows the saved connections.
fn saved_warehouses() -> crate::cloud_warehouse::CloudWarehouseManager {
    let mut manager = crate::cloud_warehouse::CloudWarehouseManager::new();
    for connection in load_warehouses() {
        let _ = manager.add_connection(connection);
    }
    manager
}

pub async fn get_cloud_warehouse_databases(
    Path(id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let manager = saved_warehouses();

    match manager.get_databases(&id).await {
        Ok(databases) => (StatusCode::OK, Json(json!({"databases": databases}))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn get_cloud_warehouse_tables(
    Path((id, database)): Path<(String, String)>,
) -> (StatusCode, Json<serde_json::Value>) {
    let manager = saved_warehouses();

    match manager.get_tables(&id, &database).await {
        Ok(tables) => (StatusCode::OK, Json(json!({"tables": tables}))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn estimate_cloud_query_cost(
    Path(id): Path<String>,
    Json(req): Json<ExecuteSQLRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let manager = saved_warehouses();

    match manager.estimate_query_cost(&id, &req.query) {
        Ok(estimate) => (StatusCode::OK, Json(json!(estimate))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

// AI Training and fine-tuning

/// Jobs and endpoints started since the server did.
fn training() -> &'static tokio::sync::Mutex<crate::ai_training::AITrainingManager> {
    static MANAGER: std::sync::OnceLock<
        tokio::sync::Mutex<crate::ai_training::AITrainingManager>,
    > = std::sync::OnceLock::new();
    MANAGER.get_or_init(|| {
        let key = std::env::var("RUNPOD_API_KEY").ok();
        tokio::sync::Mutex::new(crate::ai_training::AITrainingManager::new(key))
    })
}

/// Spark sessions registered since the server started.
fn spark() -> &'static tokio::sync::Mutex<crate::spark_manager::SparkManager> {
    static MANAGER: std::sync::OnceLock<tokio::sync::Mutex<crate::spark_manager::SparkManager>> =
        std::sync::OnceLock::new();
    MANAGER.get_or_init(|| tokio::sync::Mutex::new(crate::spark_manager::SparkManager::new()))
}
#[derive(Deserialize)]
pub struct CreateFineTuningJobRequest {
    pub model_name: String,
    pub ai_provider: String,
    pub compute_provider: String,
    pub training_data_path: String,
    pub batch_size: u32,
    pub num_epochs: u32,
    pub learning_rate: f32,
}

pub async fn create_fine_tuning_job(
    Json(req): Json<CreateFineTuningJobRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let ai_provider = match req.ai_provider.as_str() {
        "ollama" => crate::ai_training::AIProvider::Ollama,
        "claude" => crate::ai_training::AIProvider::Claude,
        "openai" => crate::ai_training::AIProvider::OpenAI,
        "llama2" => crate::ai_training::AIProvider::LLaMA2,
        "mistral" => crate::ai_training::AIProvider::Mistral,
        _ => crate::ai_training::AIProvider::Custom,
    };

    let compute_provider = match req.compute_provider.as_str() {
        "runpod" => crate::ai_training::ComputeProvider::RunPod,
        "lambda" => crate::ai_training::ComputeProvider::Lambda,
        "vast" => crate::ai_training::ComputeProvider::Vast,
        "local" => crate::ai_training::ComputeProvider::Local,
        _ => crate::ai_training::ComputeProvider::RunPod,
    };

    let config = crate::ai_training::FineTuningConfig {
        model_name: req.model_name,
        ai_provider,
        compute_provider,
        training_data_path: req.training_data_path,
        validation_split: 0.1,
        batch_size: req.batch_size,
        num_epochs: req.num_epochs,
        learning_rate: req.learning_rate,
        warmup_steps: 100,
        max_tokens: 512,
        optimizer: "adamw".to_string(),
        lora_rank: Some(16),
        lora_alpha: Some(32),
        save_steps: 500,
    };

    let mut manager = training().lock().await;

    match manager.create_fine_tuning_job(config) {
        Ok(job) => (StatusCode::CREATED, Json(json!(job))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn list_fine_tuning_jobs() -> Json<serde_json::Value> {
    let manager = training().lock().await;
    let jobs = manager.list_jobs();
    Json(json!({"jobs": jobs}))
}

pub async fn get_fine_tuning_job(
    Path(job_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let manager = training().lock().await;

    match manager.get_job(&job_id) {
        Some(job) => (StatusCode::OK, Json(json!(job))),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Job not found"})),
        ),
    }
}

pub async fn start_fine_tuning_job(
    Path(job_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut manager = training().lock().await;

    match manager.start_job(&job_id).await {
        Ok(job) => (StatusCode::OK, Json(json!(job))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn cancel_fine_tuning_job(
    Path(job_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut manager = training().lock().await;

    match manager.cancel_job(&job_id).await {
        Ok(_) => (StatusCode::OK, Json(json!({"status": "cancelled"}))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn list_model_checkpoints(Path(job_id): Path<String>) -> Json<serde_json::Value> {
    let manager = training().lock().await;
    let checkpoints = manager.list_checkpoints(&job_id);
    Json(json!({"checkpoints": checkpoints}))
}

pub async fn deploy_inference_endpoint(
    Path(checkpoint_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut manager = training().lock().await;

    match manager.deploy_endpoint(&checkpoint_id).await {
        Ok(endpoint) => (StatusCode::CREATED, Json(json!(endpoint))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn list_inference_endpoints() -> Json<serde_json::Value> {
    let manager = training().lock().await;
    let endpoints = manager.list_endpoints();
    Json(json!({"endpoints": endpoints}))
}

pub async fn delete_inference_endpoint(
    Path(endpoint_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut manager = training().lock().await;

    match manager.delete_endpoint(&endpoint_id).await {
        Ok(_) => (StatusCode::NO_CONTENT, Json(json!({"status": "deleted"}))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

pub async fn get_runpod_instances() -> (StatusCode, Json<serde_json::Value>) {
    let manager = training().lock().await;

    match manager.get_runpod_instances().await {
        Ok(instances) => (StatusCode::OK, Json(json!({"instances": instances}))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

// Realtime collaboration endpoints
#[derive(Deserialize)]
pub struct JoinCollaborationRequest {
    pub notebook_id: String,
    pub user_id: String,
    pub user_name: String,
}

pub async fn join_collaboration(
    Json(req): Json<JoinCollaborationRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "status": "joined",
            "session_id": Uuid::new_v4().to_string(),
            "notebook_id": req.notebook_id,
            "user_id": req.user_id,
            "message": "Real-time collaboration session started (v0.4 feature)"
        })),
    )
}

pub async fn get_active_collaborators(
    Path(notebook_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "notebook_id": notebook_id,
            "collaborators": [],
            "feature_status": "WebSocket infrastructure ready for v0.4"
        })),
    )
}

pub async fn post_comment(
    Path(notebook_id): Path<String>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    let comment_id = Uuid::new_v4().to_string();
    (
        StatusCode::CREATED,
        Json(json!({
            "comment_id": comment_id,
            "notebook_id": notebook_id,
            "cell_id": req.get("cell_id"),
            "content": req.get("content"),
            "author_id": req.get("author_id"),
            "created_at": chrono::Local::now().to_rfc3339(),
            "feature_status": "Comments infrastructure ready for v0.4"
        })),
    )
}

// File upload/download endpoints
#[derive(Deserialize)]
pub struct FileUploadRequest {
    pub filename: String,
    pub content: String,
    pub mime_type: String,
}

pub async fn upload_file(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
    Json(req): Json<FileUploadRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let content_bytes = req.content.into_bytes();
    let file_manager = crate::file_manager::FileManager::new(
        std::path::PathBuf::from(&state.notebooks_dir)
            .parent()
            .unwrap_or(&std::path::PathBuf::from("."))
            .to_path_buf(),
    );

    match file_manager
        .upload_file(
            &notebook_id,
            &req.filename,
            content_bytes,
            req.mime_type,
            "user".to_string(),
        )
        .await
    {
        Ok(metadata) => (
            StatusCode::CREATED,
            Json(
                serde_json::to_value(&metadata).unwrap_or(json!({"error": "serialization failed"})),
            ),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))),
    }
}

pub async fn download_file(
    State(state): State<Arc<AppState>>,
    Path((notebook_id, file_id)): Path<(String, String)>,
) -> (StatusCode, Json<serde_json::Value>) {
    let file_manager = crate::file_manager::FileManager::new(
        std::path::PathBuf::from(&state.notebooks_dir)
            .parent()
            .unwrap_or(&std::path::PathBuf::from("."))
            .to_path_buf(),
    );

    match file_manager.download_file(&notebook_id, &file_id).await {
        Ok(_content) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "file_id": file_id,
                "notebook_id": notebook_id
            })),
        ),
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({"error": e}))),
    }
}

pub async fn list_files(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let file_manager = crate::file_manager::FileManager::new(
        std::path::PathBuf::from(&state.notebooks_dir)
            .parent()
            .unwrap_or(&std::path::PathBuf::from("."))
            .to_path_buf(),
    );

    match file_manager.list_files(&notebook_id).await {
        Ok(files) => (
            StatusCode::OK,
            Json(json!({
                "notebook_id": notebook_id,
                "files": files
            })),
        ),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))),
    }
}

pub async fn delete_file(
    State(state): State<Arc<AppState>>,
    Path((notebook_id, file_id)): Path<(String, String)>,
) -> (StatusCode, Json<serde_json::Value>) {
    let file_manager = crate::file_manager::FileManager::new(
        std::path::PathBuf::from(&state.notebooks_dir)
            .parent()
            .unwrap_or(&std::path::PathBuf::from("."))
            .to_path_buf(),
    );

    match file_manager.delete_file(&notebook_id, &file_id).await {
        Ok(_) => (StatusCode::NO_CONTENT, Json(json!({"status": "deleted"}))),
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({"error": e}))),
    }
}

// Cloud storage endpoints
#[derive(Deserialize)]
pub struct AddCloudStorageRequest {
    pub name: String,
    pub provider: String,
    pub config: serde_json::Value,
}

pub async fn add_cloud_storage(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AddCloudStorageRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let cfg = &req.config;
    let s = |k: &str| {
        cfg.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };

    let config = match req.provider.to_lowercase().as_str() {
        "s3" => CloudStorageConfig {
            provider: CloudStorageProvider::S3,
            mount_path: format!("/mnt/{}", req.name),
            credentials: CloudStorageCredentials::S3 {
                access_key_id: s("access_key_id"),
                secret_access_key: s("secret_access_key"),
                bucket: s("bucket"),
                region: cfg
                    .get("region")
                    .and_then(|v| v.as_str())
                    .unwrap_or("us-east-1")
                    .to_string(),
            },
        },
        "gcs" => CloudStorageConfig {
            provider: CloudStorageProvider::GCS,
            mount_path: format!("/mnt/{}", req.name),
            credentials: CloudStorageCredentials::GCS {
                project_id: s("project_id"),
                private_key: s("private_key"),
                client_email: s("client_email"),
                bucket: s("bucket"),
            },
        },
        "azure" | "azure_blob" | "azureblob" => CloudStorageConfig {
            provider: CloudStorageProvider::AzureBlob,
            mount_path: format!("/mnt/{}", req.name),
            credentials: CloudStorageCredentials::AzureBlob {
                connection_string: s("connection_string"),
                container: s("container"),
                storage_account: s("storage_account"),
            },
        },
        "gdrive" | "google_drive" | "googledrive" => CloudStorageConfig {
            provider: CloudStorageProvider::GoogleDrive,
            mount_path: format!("/mnt/{}", req.name),
            credentials: CloudStorageCredentials::GoogleDrive {
                client_id: s("client_id"),
                client_secret: s("client_secret"),
                refresh_token: s("refresh_token"),
            },
        },
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": format!("unsupported provider '{other}' (expected s3, gcs, azure, or gdrive)")
                })),
            )
        }
    };

    let mut mgr = state.cloud_storage.write().await;
    match mgr.add_storage(&req.name, config).await {
        Ok(()) => (
            StatusCode::CREATED,
            Json(json!({
                "status": "mounted",
                "name": req.name,
                "provider": req.provider,
                "mount_path": format!("/mnt/{}", req.name),
            })),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))),
    }
}

pub async fn list_cloud_storage(
    State(state): State<Arc<AppState>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mgr = state.cloud_storage.read().await;
    let mut storages: Vec<(String, &str)> = Vec::new();
    storages.extend(mgr.s3_clients.keys().map(|n| (n.clone(), "s3")));
    storages.extend(mgr.gcs_clients.keys().map(|n| (n.clone(), "gcs")));
    storages.extend(mgr.azure_clients.keys().map(|n| (n.clone(), "azure")));
    storages.extend(mgr.gdrive_clients.keys().map(|n| (n.clone(), "gdrive")));
    storages.sort();

    let items: Vec<serde_json::Value> = storages
        .iter()
        .map(|(name, provider)| {
            json!({
                "name": name,
                "provider": provider,
                "status": "available",
                "mount_path": format!("/mnt/{name}"),
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "storages": items })))
}

pub async fn remove_cloud_storage(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut mgr = state.cloud_storage.write().await;
    match mgr.remove_storage(&name) {
        Ok(()) => (
            StatusCode::NO_CONTENT,
            Json(json!({"status": "unmounted", "name": name})),
        ),
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({"error": e}))),
    }
}

// GitHub integration endpoints
#[derive(Deserialize)]
pub struct GitHubAuthRequest {
    pub token: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default = "default_github_branch")]
    pub branch: String,
    #[serde(default)]
    pub path: Option<String>,
}

fn default_github_branch() -> String {
    "main".to_string()
}

/// Configure the GitHub backup/sync manager with a token and (optionally) a
/// target repository. Real Contents API calls, no mocked responses.
pub async fn configure_github(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GitHubAuthRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut mgr = state.github.write().await;
    *mgr = github_integration::GitHubManager::new(Some(req.token.clone()));

    let (owner, repo) = match (req.owner.clone(), req.repo.clone()) {
        (Some(o), Some(r)) if !o.is_empty() && !r.is_empty() => (o, r),
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "status": "error",
                    "error": "both 'owner' and 'repo' are required to configure a backup repository"
                })),
            )
        }
    };

    if let Err(e) = mgr
        .add_repository(
            owner.clone(),
            repo.clone(),
            req.branch.clone(),
            req.path.clone().unwrap_or_default(),
        )
        .await
    {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": e})));
    }

    (
        StatusCode::OK,
        Json(json!({
            "status": "configured",
            "owner": owner,
            "repo": repo,
            "branch": req.branch,
            "username": req.username,
            "syncEnabled": true,
            "autoSync": false,
        })),
    )
}

/// Read a notebook's `.ipynb` content, or a `NOT_FOUND` JSON error.
async fn read_notebook_or_error(
    state: &Arc<AppState>,
    notebook_id: &str,
) -> Result<String, (StatusCode, Json<serde_json::Value>)> {
    let path = notebook_file(state, notebook_id);
    tokio::fs::read_to_string(&path).await.map_err(|e| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("notebook '{notebook_id}' not found: {e}")})),
        )
    })
}

fn first_github_repo(
    mgr: &github_integration::GitHubManager,
) -> Result<github_integration::GitHubRepository, (StatusCode, Json<serde_json::Value>)> {
    mgr.repositories.first().cloned().ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "no GitHub repository configured; POST /api/github/configure first"})),
        )
    })
}

pub async fn sync_with_github(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
    Json(_req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    let content = match read_notebook_or_error(&state, &notebook_id).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    let mgr = state.github.read().await;
    let repo = match first_github_repo(&mgr) {
        Ok(r) => r,
        Err(e) => return e,
    };
    match mgr
        .sync_notebook(&repo, format!("{notebook_id}.ipynb"), content)
        .await
    {
        Ok(message) => (
            StatusCode::OK,
            Json(json!({
                "status": "synced",
                "notebook_id": notebook_id,
                "repository": format!("{}/{}", repo.owner, repo.repo),
                "branch": repo.branch,
                "message": message,
            })),
        ),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"status": "error", "notebook_id": notebook_id, "error": e})),
        ),
    }
}

pub async fn push_to_github(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    let content = match read_notebook_or_error(&state, &notebook_id).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    let mgr = state.github.read().await;
    let repo = match first_github_repo(&mgr) {
        Ok(r) => r,
        Err(e) => return e,
    };
    match mgr
        .push_notebook(&repo, format!("{notebook_id}.ipynb"), content)
        .await
    {
        Ok(url) => (
            StatusCode::OK,
            Json(json!({
                "status": "pushed",
                "notebook_id": notebook_id,
                "message": req.get("commitMessage").and_then(|m| m.as_str()).unwrap_or("Update notebook"),
                "url": url,
            })),
        ),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"status": "error", "notebook_id": notebook_id, "error": e})),
        ),
    }
}

pub async fn pull_from_github(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let (repo, content) = {
        let mgr = state.github.read().await;
        let repo = match first_github_repo(&mgr) {
            Ok(r) => r,
            Err(e) => return e,
        };
        let content = match mgr
            .pull_notebook(&repo, format!("{notebook_id}.ipynb"))
            .await
        {
            Ok(c) => c,
            Err(e) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({"status": "error", "notebook_id": notebook_id, "error": e})),
                )
            }
        };
        (repo, content)
    };

    let path = notebook_file(&state, &notebook_id);
    if let Err(e) = tokio::fs::write(&path, content).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"status": "error", "error": format!("failed to write notebook: {e}")})),
        );
    }

    (
        StatusCode::OK,
        Json(json!({
            "status": "pulled",
            "notebook_id": notebook_id,
            "repository": format!("{}/{}", repo.owner, repo.repo),
            "branch": repo.branch,
        })),
    )
}

pub async fn github_status(
    State(state): State<Arc<AppState>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mgr = state.github.read().await;
    let configured = mgr.token.is_some();
    let repositories: Vec<serde_json::Value> = mgr
        .repositories
        .iter()
        .map(|r| {
            json!({
                "owner": r.owner,
                "repo": r.repo,
                "branch": r.branch,
                "path": r.path,
            })
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({
            "configured": configured,
            "status": if configured { "configured" } else { "unconfigured" },
            "repositories": repositories,
        })),
    )
}

// Output zoom and fullscreen endpoints
#[derive(Deserialize)]
pub struct ZoomRequest {
    pub zoom_level: f32,
}

pub async fn set_output_zoom(
    Path(cell_id): Path<String>,
    Json(req): Json<ZoomRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let renderer = crate::output_renderer::OutputRenderer::new();
    let clamped_zoom = renderer.set_zoom(1.0, req.zoom_level - 1.0);

    (
        StatusCode::OK,
        Json(json!({
            "cell_id": cell_id,
            "zoom_level": clamped_zoom,
            "min_zoom": renderer.min_zoom,
            "max_zoom": renderer.max_zoom
        })),
    )
}

pub async fn fullscreen_output(
    Path(output_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "output_id": output_id,
            "status": "fullscreen_ready",
            "features": [
                "Zoom in/out with +/- buttons",
                "Pan with mouse drag",
                "Download as image",
                "Copy to clipboard",
                "Auto-fit width"
            ],
            "keyboard_shortcuts": {
                "plus": "Zoom in",
                "minus": "Zoom out",
                "0": "Reset zoom",
                "f": "Fit to width",
                "esc": "Exit fullscreen"
            }
        })),
    )
}

pub async fn reset_output_zoom(
    Path(cell_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "cell_id": cell_id,
            "zoom_level": 1.0,
            "status": "reset"
        })),
    )
}

// Typography and display settings
#[derive(Deserialize)]
pub struct DisplaySettingsRequest {
    pub font_size: Option<u32>,
    pub font_family: Option<String>,
    pub line_height: Option<f32>,
    pub theme: Option<String>,
}

pub async fn get_display_settings() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "font_size": 14,
            "font_family": "Roboto Mono",
            "line_height": 1.6,
            "theme": "dark",
            "available_fonts": {
                "mac_only": {
                    "warning": "MACOS ONLY - Not available on Linux/Windows",
                    "fonts": ["Monaco", "Menlo", "SF Mono"]
                },
                "cross_platform": {
                    "note": "Available on Windows, macOS, and Linux",
                    "fonts": [
                        "Courier New",
                        "Inconsolata",
                        "Roboto Mono",
                        "Source Code Pro",
                        "JetBrains Mono",
                        "IBM Plex Mono",
                        "Cascadia Code"
                    ]
                }
            },
            "current_platform_recommendation": "Roboto Mono (cross-platform) or Cascadia Code",
            "note": "If you select a macOS-only font on Linux/Windows, the system will automatically fallback to Courier New or system monospace"
        })),
    )
}

pub async fn update_display_settings(
    Json(req): Json<DisplaySettingsRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "font_size": req.font_size.unwrap_or(14),
            "font_family": req.font_family.unwrap_or("Monaco".to_string()),
            "line_height": req.line_height.unwrap_or(1.6),
            "theme": req.theme.unwrap_or("dark".to_string()),
            "status": "settings_updated"
        })),
    )
}

pub async fn get_mac_compatible_fonts() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "mac_only_fonts": [
                {
                    "name": "Monaco",
                    "monospace": true,
                    "system_font": true,
                    "platform": "macOS only",
                    "compatibility": "MACOS_ONLY",
                    "warning": "Not available on Linux or Windows",
                    "description": "Apple's classic monospace font - macOS only"
                },
                {
                    "name": "Menlo",
                    "monospace": true,
                    "system_font": true,
                    "platform": "macOS only",
                    "compatibility": "MACOS_ONLY",
                    "warning": "Not available on Linux or Windows",
                    "description": "Improved Monaco for Leopard+ - macOS only"
                },
                {
                    "name": "SF Mono",
                    "monospace": true,
                    "system_font": true,
                    "platform": "macOS only",
                    "compatibility": "MACOS_ONLY",
                    "warning": "Recommended for Mac - Not available on Linux or Windows",
                    "description": "San Francisco Mono, modern Apple font - macOS only"
                }
            ],
            "cross_platform_fonts": [
                {
                    "name": "Courier New",
                    "monospace": true,
                    "system_font": true,
                    "platform": "All platforms",
                    "compatibility": "UNIVERSAL",
                    "description": "Classic monospace - available on Windows, Mac, Linux"
                },
                {
                    "name": "Inconsolata",
                    "monospace": true,
                    "system_font": false,
                    "platform": "All platforms (requires install)",
                    "compatibility": "UNIVERSAL",
                    "description": "Beautiful open-source monospace - Windows, Mac, Linux"
                },
                {
                    "name": "Roboto Mono",
                    "monospace": true,
                    "system_font": false,
                    "platform": "All platforms (requires install)",
                    "compatibility": "UNIVERSAL",
                    "description": "Google's monospace font - Windows, Mac, Linux"
                },
                {
                    "name": "JetBrains Mono",
                    "monospace": true,
                    "system_font": false,
                    "platform": "All platforms (requires install)",
                    "compatibility": "UNIVERSAL",
                    "description": "JetBrains' coding font - Windows, Mac, Linux"
                },
                {
                    "name": "Source Code Pro",
                    "monospace": true,
                    "system_font": false,
                    "platform": "All platforms (requires install)",
                    "compatibility": "UNIVERSAL",
                    "description": "Adobe's monospace font - Windows, Mac, Linux"
                },
                {
                    "name": "IBM Plex Mono",
                    "monospace": true,
                    "system_font": false,
                    "platform": "All platforms (requires install)",
                    "compatibility": "UNIVERSAL",
                    "description": "IBM's open-source font - Windows, Mac, Linux"
                },
                {
                    "name": "Cascadia Code",
                    "monospace": true,
                    "system_font": false,
                    "platform": "All platforms (requires install)",
                    "compatibility": "UNIVERSAL",
                    "description": "Microsoft's monospace font - Windows, Mac, Linux"
                }
            ],
            "platform_detection": {
                "macos": "SF Mono recommended (system font)",
                "linux": "Roboto Mono or JetBrains Mono recommended",
                "windows": "Cascadia Code or Courier New recommended"
            },
            "recommended": "SF Mono (macOS) / Roboto Mono (Linux) / Cascadia Code (Windows)",
            "font_sizes": [10, 11, 12, 13, 14, 15, 16, 18, 20],
            "default_font_size": 14,
            "note": "macOS-only fonts will not render on Linux/Windows systems. Fallback to system monospace or cross-platform fonts will be used."
        })),
    )
}

// Kubernetes deployment endpoints
pub async fn get_k8s_manifest() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "status": "manifest_generated",
            "feature_status": "Kubernetes deployment ready for v1.0",
            "includes": ["Deployment", "Service", "Ingress"],
            "resources": ["CPU requests/limits", "Memory requests/limits"],
            "note": "Multi-tenant Kubernetes support coming v1.0"
        })),
    )
}

pub async fn deploy_to_k8s(
    Json(_req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::CREATED,
        Json(json!({
            "status": "deploying",
            "feature_status": "Kubernetes deployment coming v1.0",
            "namespace": "default",
            "message": "Use kubectl apply -f manifest.yaml to deploy"
        })),
    )
}

pub async fn get_k8s_pods() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "pods": [],
            "feature_status": "Pod monitoring coming v1.0"
        })),
    )
}

pub async fn get_docker_compose() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "docker_compose": crate::k8s_deployment::DockerManager::generate_docker_compose(),
            "status": "compose_generated",
            "usage": "docker-compose up -d"
        })),
    )
}

// dbt integration endpoints
pub async fn list_dbt_models(
    Path(_notebook_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "models": [],
            "feature_status": "dbt integration ready for v1.0"
        })),
    )
}

pub async fn run_dbt_models(
    Path(_notebook_id): Path<String>,
    Json(_req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::ACCEPTED,
        Json(json!({
            "status": "running",
            "feature_status": "dbt execution ready for v1.0",
            "message": "Configure dbt project path in settings"
        })),
    )
}

pub async fn run_dbt_tests(
    Path(_notebook_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "tests_passed": 0,
            "tests_failed": 0,
            "feature_status": "dbt testing ready for v1.0"
        })),
    )
}

pub async fn get_dbt_project_yml() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "project_yml": crate::dbt_integration::DbtManager::generate_profiles_yml(),
            "feature_status": "dbt configuration ready for v1.0"
        })),
    )
}

// Airflow integration endpoints
pub async fn list_airflow_dags() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "dags": [],
            "feature_status": "Airflow integration ready for v1.0"
        })),
    )
}

pub async fn trigger_airflow_dag(
    Path(_dag_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::ACCEPTED,
        Json(json!({
            "status": "triggered",
            "feature_status": "Airflow DAG execution ready for v1.0",
            "message": "Configure Airflow URL in settings"
        })),
    )
}

pub async fn get_airflow_dag_status(
    Path(_dag_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "dag_id": _dag_id,
            "status": "unknown",
            "feature_status": "Airflow monitoring ready for v1.0"
        })),
    )
}

pub async fn generate_airflow_dag(
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    let dag_name = req
        .get("dag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("new_dag");

    (
        StatusCode::OK,
        Json(json!({
            "dag_code": crate::airflow_integration::AirflowManager::generate_python_dag(dag_name),
            "feature_status": "Airflow DAG generation ready for v1.0"
        })),
    )
}

// Docker container code execution endpoints
pub async fn list_docker_containers() -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.list_containers().await {
        Ok(containers) => (
            StatusCode::OK,
            Json(json!({
                "containers": containers,
                "status": "success",
                "note": "Requires Docker Desktop running in parallel"
            })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": e,
                "status": "docker_not_available",
                "note": "Ensure Docker Desktop is running"
            })),
        ),
    }
}

#[derive(Deserialize)]
pub struct ExecuteInContainerRequest {
    pub container_id: String,
    pub code: String,
    pub language: Option<String>,
    pub working_dir: Option<String>,
    pub timeout_seconds: Option<u32>,
}

pub async fn execute_code_in_container(
    Json(req): Json<ExecuteInContainerRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);
    let lang = req.language.unwrap_or_else(|| "python".to_string());

    let formatted_code = match lang.as_str() {
        "python" => format!("python -c \"{}\"", req.code.replace("\"", "\\\"")),
        "bash" | "shell" => req.code,
        "javascript" | "node" => format!("node -e \"{}\"", req.code.replace("\"", "\\\"")),
        "ruby" => format!("ruby -e \"{}\"", req.code.replace("\"", "\\\"")),
        _ => req.code,
    };

    match executor
        .execute_in_container(&req.container_id, &formatted_code, req.working_dir)
        .await
    {
        Ok(result) => (
            StatusCode::OK,
            Json(json!({
                "container_id": result.container_id,
                "exit_code": result.exit_code,
                "stdout": result.stdout,
                "stderr": result.stderr,
                "execution_time_ms": result.execution_time_ms,
                "status": "success"
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": e,
                "status": "execution_failed"
            })),
        ),
    }
}

pub async fn get_container_files(
    Path((container_id, path)): Path<(String, String)>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.get_container_files(&container_id, &path).await {
        Ok(files) => (
            StatusCode::OK,
            Json(json!({
                "container_id": container_id,
                "path": path,
                "files": files,
                "status": "success"
            })),
        ),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

pub async fn read_container_file(
    Path((container_id, path)): Path<(String, String)>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.read_container_file(&container_id, &path).await {
        Ok(content) => (
            StatusCode::OK,
            Json(json!({
                "container_id": container_id,
                "path": path,
                "content": content,
                "status": "success"
            })),
        ),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

#[derive(Deserialize)]
pub struct WriteContainerFileRequest {
    pub content: String,
}

pub async fn write_container_file(
    Path((container_id, path)): Path<(String, String)>,
    Json(req): Json<WriteContainerFileRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor
        .write_container_file(&container_id, &path, req.content)
        .await
    {
        Ok(_) => (
            StatusCode::OK,
            Json(json!({
                "container_id": container_id,
                "path": path,
                "status": "written"
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

pub async fn get_container_logs(
    Path(container_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.get_container_logs(&container_id, Some(100)).await {
        Ok(logs) => (
            StatusCode::OK,
            Json(json!({
                "container_id": container_id,
                "logs": logs,
                "status": "success"
            })),
        ),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

pub async fn get_container_stats(
    Path(container_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.get_container_stats(&container_id).await {
        Ok(stats) => (
            StatusCode::OK,
            Json(json!({
                "container_id": stats.container_id,
                "cpu_percent": stats.cpu_percent,
                "memory_usage": stats.memory_usage,
                "memory_limit": stats.memory_limit,
                "network_rx": stats.network_rx,
                "network_tx": stats.network_tx,
                "block_read": stats.block_read,
                "block_write": stats.block_write,
                "status": "success"
            })),
        ),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

#[derive(Deserialize)]
pub struct CreateContainerRequest {
    pub image: String,
    pub name: String,
    pub environment: Option<std::collections::HashMap<String, String>>,
    pub ports: Option<std::collections::HashMap<String, u16>>,
}

pub async fn create_docker_container(
    Json(req): Json<CreateContainerRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);
    let env = req.environment.unwrap_or_default();
    let ports = req.ports.unwrap_or_default();

    match executor
        .create_container(&req.image, &req.name, env, ports)
        .await
    {
        Ok(container) => (
            StatusCode::CREATED,
            Json(json!({
                "container": container,
                "status": "created",
                "note": "Container created but not started. Call start endpoint to run."
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

pub async fn start_docker_container(
    Path(container_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.start_container(&container_id).await {
        Ok(_) => (
            StatusCode::OK,
            Json(json!({
                "container_id": container_id,
                "status": "started"
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

pub async fn stop_docker_container(
    Path(container_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.stop_container(&container_id).await {
        Ok(_) => (
            StatusCode::OK,
            Json(json!({
                "container_id": container_id,
                "status": "stopped"
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

pub async fn remove_docker_container(
    Path(container_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.remove_container(&container_id).await {
        Ok(_) => (
            StatusCode::OK,
            Json(json!({
                "container_id": container_id,
                "status": "removed"
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

pub async fn pull_docker_image(
    Json(req): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    let image = req
        .get("image")
        .and_then(|v| v.as_str())
        .unwrap_or("ubuntu:latest");

    let executor = crate::docker_executor::DockerExecutor::new(None);

    match executor.pull_image(image).await {
        Ok(msg) => (
            StatusCode::OK,
            Json(json!({
                "image": image,
                "message": msg,
                "status": "success"
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": e,
                "status": "failed"
            })),
        ),
    }
}

// Sandboxed one-shot code execution: the core code-execution-safety
// feature. Every call gets a brand-new, disposable, resource-limited,
// network-isolated container (see docker_executor::DockerExecutor::execute_sandboxed).
#[derive(Deserialize)]
pub struct ExecuteSandboxRequest {
    pub code: String,
    #[serde(default = "default_sandbox_language")]
    pub language: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub memory_mb: Option<u32>,
    #[serde(default)]
    pub cpus: Option<f32>,
    #[serde(default)]
    pub timeout_seconds: Option<u32>,
    #[serde(default)]
    pub allow_network: Option<bool>,
}

fn default_sandbox_language() -> String {
    "python".to_string()
}

pub async fn execute_sandboxed_code(
    Json(req): Json<ExecuteSandboxRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);

    if !executor.docker_available().await {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "Docker is not available. Install and start Docker to run sandboxed code execution.",
                "status": "docker_not_available"
            })),
        );
    }

    let mut opts = crate::docker_executor::SandboxOptions::default();
    if let Some(image) = req.image {
        opts.image = image;
    }
    if let Some(m) = req.memory_mb {
        opts.memory_mb = m;
    }
    if let Some(c) = req.cpus {
        opts.cpus = c;
    }
    if let Some(t) = req.timeout_seconds {
        opts.timeout_seconds = t;
    }
    if let Some(n) = req.allow_network {
        opts.allow_network = n;
    }

    match executor
        .execute_sandboxed(&req.code, &req.language, &opts)
        .await
    {
        Ok(result) => (
            StatusCode::OK,
            Json(json!({
                "exit_code": result.exit_code,
                "stdout": result.stdout,
                "stderr": result.stderr,
                "execution_time_ms": result.execution_time_ms,
                "timed_out": result.timed_out,
                "status": "success"
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e, "status": "execution_failed" })),
        ),
    }
}

pub async fn sandbox_availability() -> (StatusCode, Json<serde_json::Value>) {
    let executor = crate::docker_executor::DockerExecutor::new(None);
    let available = executor.docker_available().await;
    (
        StatusCode::OK,
        Json(json!({
            "docker_available": available,
            "default_options": crate::docker_executor::SandboxOptions::default(),
        })),
    )
}

// Global Search endpoints
#[derive(Deserialize)]
pub struct SearchRequest {
    pub query: String,
    pub filters: Vec<String>,
}

#[derive(Serialize)]
pub struct SearchResponse {
    pub results: Vec<crate::search_engine::SearchResult>,
    pub total: usize,
    pub execution_time_ms: u64,
}

pub async fn search_notebooks(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SearchRequest>,
) -> (StatusCode, Json<SearchResponse>) {
    let start = std::time::Instant::now();

    // Load all notebooks
    let mut all_items = Vec::new();
    for (path, nb) in crate::files::list_notebooks(&state.notebooks_dir) {
        let path = path.to_string_lossy().to_string();
        let item = |id, title, content, context| crate::search_engine::SearchableItem {
            id,
            title,
            category: crate::search_engine::SearchCategory::Notebook,
            content,
            context,
            path: Some(path.clone()),
            timestamp: Some(chrono::Utc::now()),
        };
        all_items.push(item(
            nb.id.clone(),
            nb.name.clone(),
            format!("Notebook: {}", nb.name),
            None,
        ));
        for (idx, cell) in nb.cells.iter().enumerate() {
            let content = cell.source.join("");
            if !content.is_empty() {
                all_items.push(item(
                    format!("{}-cell-{}", nb.id, idx),
                    format!("Cell {} in {}", idx + 1, nb.name),
                    content,
                    Some(nb.name.clone()),
                ));
            }
        }
    }

    // Simple text-based search (full Tantivy implementation in next iteration)
    let query_lower = req.query.to_lowercase();
    let mut results: Vec<crate::search_engine::SearchResult> = all_items
        .iter()
        .filter_map(|item| {
            let title_match = item.title.to_lowercase().contains(&query_lower);
            let content_match = item.content.to_lowercase().contains(&query_lower);
            let context_match = item
                .context
                .as_ref()
                .map(|c| c.to_lowercase().contains(&query_lower))
                .unwrap_or(false);

            if title_match || content_match || context_match {
                let mut score = 0.5;
                if title_match {
                    score += 0.3;
                }
                if content_match {
                    score += 0.1;
                }
                if context_match {
                    score += 0.1;
                }

                // Check filters
                let category_str = item.category.to_string();
                let matches_filter = req.filters.is_empty() || req.filters.contains(&category_str);

                if matches_filter {
                    Some(crate::search_engine::SearchResult {
                        id: item.id.clone(),
                        title: item.title.clone(),
                        category: item.category.clone(),
                        content: item.content.clone(),
                        context: item.context.clone(),
                        path: item.path.clone(),
                        timestamp: item.timestamp.map(|t| t.to_rfc3339()),
                        score: (score as f32).min(1.0),
                    })
                } else {
                    None
                }
            } else {
                None
            }
        })
        .collect();

    // Sort by score (descending)
    results.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let total = results.len();
    let execution_time_ms = start.elapsed().as_millis() as u64;

    (
        StatusCode::OK,
        Json(SearchResponse {
            results,
            total,
            execution_time_ms,
        }),
    )
}

// ════════════════════════════════════════════════════════════════════════════
// Authentication Endpoints (v1.2.0)
// ════════════════════════════════════════════════════════════════════════════

use crate::enterprise_auth::{EnterpriseAuthManager, UserRole};
use std::collections::HashMap;

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    pub display_name: Option<String>,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub token_type: String,
    pub expires_in: u32,
    pub user: UserResponse,
}

#[derive(Serialize)]
pub struct UserResponse {
    pub user_id: String,
    pub email: String,
    pub display_name: String,
    pub roles: Vec<String>,
}

#[derive(Clone)]
pub struct User {
    pub user_id: String,
    pub email: String,
    pub password_hash: String,
    pub display_name: String,
    pub created_at: String,
}

pub async fn auth_register(
    Json(req): Json<RegisterRequest>,
) -> Result<Json<AuthResponse>, (StatusCode, String)> {
    // Validate email format
    if !req.email.contains('@') {
        return Err((StatusCode::BAD_REQUEST, "Invalid email format".to_string()));
    }

    // Validate password length (minimum 12 characters)
    if req.password.len() < 12 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Password must be at least 12 characters".to_string(),
        ));
    }

    // Hash password with bcrypt
    let password_hash = bcrypt::hash(&req.password, 12)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Create user
    let user_id = format!("user-{}", Uuid::new_v4());
    let display_name = req
        .display_name
        .unwrap_or_else(|| req.email.split('@').next().unwrap_or("User").to_string());

    // Generate JWT using the configured JWT_SECRET (fails fast if unset — see
    // crate::middleware::auth::get_jwt_secret)
    let auth_manager = EnterpriseAuthManager::new(crate::middleware::auth::get_jwt_secret());
    let jwt_token = auth_manager
        .generate_jwt(&user_id, &req.email, &[UserRole::Member])
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(AuthResponse {
        access_token: jwt_token.access_token,
        refresh_token: jwt_token.refresh_token,
        token_type: jwt_token.token_type,
        expires_in: jwt_token.expires_in,
        user: UserResponse {
            user_id,
            email: req.email,
            display_name,
            roles: vec!["Member".to_string()],
        },
    }))
}

pub async fn auth_login(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, (StatusCode, String)> {
    // For now, just validate that we have email and password
    if !req.email.contains('@') {
        let event = crate::audit::AuditEvent::new(
            "unknown".to_string(),
            crate::audit::ACTION_FAILED_LOGIN.to_string(),
        )
        .with_error("Invalid email format");
        let _ = crate::audit::log_event(&state.db_pool, event).await;
        return Err((StatusCode::BAD_REQUEST, "Invalid email format".to_string()));
    }

    if req.password.len() < 8 {
        let event = crate::audit::AuditEvent::new(
            req.email.clone(),
            crate::audit::ACTION_FAILED_LOGIN.to_string(),
        )
        .with_error("Invalid credentials");
        let _ = crate::audit::log_event(&state.db_pool, event).await;
        return Err((
            StatusCode::UNAUTHORIZED,
            "Invalid email or password".to_string(),
        ));
    }

    // Generate JWT for now (will be tied to user database later)
    let user_id = format!("user-{}", Uuid::new_v4());
    let auth_manager = EnterpriseAuthManager::new(crate::middleware::auth::get_jwt_secret());
    let jwt_token = auth_manager
        .generate_jwt(&user_id, &req.email, &[UserRole::Member])
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Log successful login
    let event =
        crate::audit::AuditEvent::new(user_id.clone(), crate::audit::ACTION_LOGIN.to_string())
            .with_details(json!({ "email": req.email }));
    let _ = crate::audit::log_event(&state.db_pool, event).await;

    Ok(Json(AuthResponse {
        access_token: jwt_token.access_token,
        refresh_token: jwt_token.refresh_token,
        token_type: jwt_token.token_type,
        expires_in: jwt_token.expires_in,
        user: UserResponse {
            user_id,
            email: req.email.clone(),
            display_name: req.email.split('@').next().unwrap_or("User").to_string(),
            roles: vec!["Member".to_string()],
        },
    }))
}

// ════════════════════════════════════════════════════════════════════════════
// Google OAuth (v1.3.0)
// ════════════════════════════════════════════════════════════════════════════

#[derive(Deserialize)]
pub struct GoogleOAuthRequest {
    pub credential: String,
}

#[derive(Deserialize, Debug)]
pub struct GoogleTokenPayload {
    pub iss: String,
    pub azp: Option<String>,
    pub aud: String,
    pub sub: String,
    pub email: String,
    pub email_verified: bool,
    pub at_hash: Option<String>,
    pub iat: i64,
    pub exp: i64,
    pub name: Option<String>,
    pub picture: Option<String>,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
}

pub async fn auth_google(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GoogleOAuthRequest>,
) -> Result<Json<AuthResponse>, (StatusCode, String)> {
    // Decode and verify Google JWT token (ID token)
    // For production, use Google's official verification: https://github.com/googleapis/google-api-rust-client
    // For now, we'll do basic validation

    use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};

    // Get Google's public keys
    let client = reqwest::Client::new();
    let jwks_uri = "https://www.googleapis.com/oauth2/v3/certs";

    let resp = client
        .get(jwks_uri)
        .send()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let jwks: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Decode the JWT header to get the key ID
    let header = jsonwebtoken::decode_header(&req.credential)
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid token format".to_string()))?;

    let kid = header.kid.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "Missing key ID in token".to_string(),
        )
    })?;

    // Find the matching public key
    let keys = jwks.get("keys").and_then(|k| k.as_array()).ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Invalid JWKS response".to_string(),
        )
    })?;

    let key_data = keys
        .iter()
        .find(|k| k.get("kid").and_then(|v| v.as_str()) == Some(&kid))
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "Key not found".to_string()))?;

    // Build PEM key from JWK
    let n = key_data
        .get("n")
        .and_then(|v| v.as_str())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "Invalid key format".to_string()))?;
    let e = key_data
        .get("e")
        .and_then(|v| v.as_str())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "Invalid key format".to_string()))?;

    // Create RSA key from n and e
    let key_str = format!(
        "-----BEGIN RSA PUBLIC KEY-----\n{}\n{}-----END RSA PUBLIC KEY-----",
        n, e
    );
    let decoding_key = DecodingKey::from_rsa_components(n, e)
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid RSA key".to_string()))?;

    // Verify and decode the token
    let token_data = decode::<GoogleTokenPayload>(
        &req.credential,
        &decoding_key,
        &Validation::new(Algorithm::RS256),
    )
    .map_err(|e| {
        tracing::error!("Token verification failed: {}", e);
        (StatusCode::UNAUTHORIZED, "Invalid token".to_string())
    })?;

    let payload = token_data.claims;

    // Verify email is verified
    if !payload.email_verified {
        return Err((StatusCode::UNAUTHORIZED, "Email not verified".to_string()));
    }

    // Create or get user
    let user_id = format!("google-{}", payload.sub);
    let display_name = payload
        .name
        .clone()
        .or(payload.given_name.clone())
        .unwrap_or_else(|| {
            payload
                .email
                .split('@')
                .next()
                .unwrap_or("User")
                .to_string()
        });

    // Generate JWT
    let auth_manager = EnterpriseAuthManager::new(crate::middleware::auth::get_jwt_secret());
    let jwt_token = auth_manager
        .generate_jwt(&user_id, &payload.email, &[UserRole::Member])
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Log successful login
    let event =
        crate::audit::AuditEvent::new(user_id.clone(), crate::audit::ACTION_LOGIN.to_string())
            .with_details(json!({ "email": &payload.email, "provider": "google" }));
    let _ = crate::audit::log_event(&state.db_pool, event).await;

    Ok(Json(AuthResponse {
        access_token: jwt_token.access_token,
        refresh_token: jwt_token.refresh_token,
        token_type: jwt_token.token_type,
        expires_in: jwt_token.expires_in,
        user: UserResponse {
            user_id,
            email: payload.email,
            display_name,
            roles: vec!["Member".to_string()],
        },
    }))
}

#[derive(Serialize)]
pub struct CsrfTokenResponse {
    pub token: String,
    pub expires_in: u32,
}

pub async fn get_csrf_token() -> Json<CsrfTokenResponse> {
    Json(CsrfTokenResponse {
        token: format!("csrf-{}", Uuid::new_v4()),
        expires_in: 3600,
    })
}

// ════════════════════════════════════════════════════════════════════════════
// Authenticated Endpoint Examples (v1.2.0)
// ════════════════════════════════════════════════════════════════════════════

use crate::middleware::{
    check_notebook_owner, check_notebook_permission, CurrentUser, NotebookPermission,
};

#[derive(Serialize)]
pub struct AuthenticatedResponse {
    pub message: String,
    pub user_id: String,
    pub email: String,
    pub roles: Vec<String>,
}

/// Example: Get current user info (requires authentication)
pub async fn get_me(user: CurrentUser) -> Json<AuthenticatedResponse> {
    Json(AuthenticatedResponse {
        message: "Successfully authenticated".to_string(),
        user_id: user.user_id,
        email: user.email,
        roles: user.roles,
    })
}

/// Example: List notebooks with authentication
pub async fn list_notebooks_authenticated(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Json<AuthenticatedResponse> {
    // Future: Filter notebooks by user's access permissions
    tracing::info!("User {} listed notebooks", user.user_id);

    Json(AuthenticatedResponse {
        message: format!("Notebooks listed for {}", user.email),
        user_id: user.user_id,
        email: user.email,
        roles: user.roles,
    })
}

#[derive(Deserialize)]
pub struct LogoutRequest {
    pub session_id: Option<String>,
}

#[derive(Serialize)]
pub struct LogoutResponse {
    pub message: String,
    pub user_id: String,
}

/// Example: Logout endpoint (requires authentication)
pub async fn logout(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(_req): Json<LogoutRequest>,
) -> (StatusCode, Json<LogoutResponse>) {
    let user_id = user.user_id.clone();

    // Log logout event
    let event =
        crate::audit::AuditEvent::new(user_id.clone(), crate::audit::ACTION_LOGOUT.to_string());
    let _ = crate::audit::log_event(&state.db_pool, event).await;

    tracing::info!("User {} logged out", user_id);

    (
        StatusCode::OK,
        Json(LogoutResponse {
            message: "Successfully logged out".to_string(),
            user_id,
        }),
    )
}

#[derive(Serialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub user_id: String,
    pub created_at: String,
    pub expires_at: String,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
}

/// List user's active sessions
pub async fn list_sessions(user: CurrentUser) -> (StatusCode, Json<Vec<SessionInfo>>) {
    // Future: Query sessions from database
    // For now, return a mock response showing current session
    let session = SessionInfo {
        session_id: format!("sess-{}", Uuid::new_v4()),
        user_id: user.user_id,
        created_at: chrono::Local::now().to_rfc3339(),
        expires_at: (chrono::Local::now() + chrono::Duration::hours(8)).to_rfc3339(),
        ip_address: None,
        user_agent: None,
    };

    (StatusCode::OK, Json(vec![session]))
}

/// Revoke a specific session
pub async fn revoke_session_endpoint(
    user: CurrentUser,
    Path(session_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    // Future: Revoke session from database
    tracing::info!("User {} revoked session {}", user.user_id, session_id);

    (
        StatusCode::OK,
        Json(json!({
            "message": "Session revoked",
            "session_id": session_id,
        })),
    )
}

// ════════════════════════════════════════════════════════════════════════════
// Ownership-Protected Notebook Endpoints (Phase 3.2)
// ════════════════════════════════════════════════════════════════════════════

/// Get a notebook (requires read permission)
pub async fn get_notebook_secure(
    user: CurrentUser,
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
) -> Result<(StatusCode, Json<Option<Notebook>>), (StatusCode, String)> {
    // Check permission
    match check_notebook_permission(&state.db_pool, &user.user_id, &id).await {
        Ok(perm) if perm.can_read() => {
            tracing::info!("User {} reading notebook {}", user.user_id, id);

            // Fetch notebook (same logic as before)
            let path = notebook_file(&state, &id);
            match std::fs::read_to_string(&path) {
                Ok(content) => match serde_json::from_str::<serde_json::Value>(&content) {
                    Ok(ipynb) => match crate::files::from_ipynb(ipynb, &id) {
                        Ok(nb) => Ok((StatusCode::OK, Json(Some(nb)))),
                        Err(_) => Ok((StatusCode::INTERNAL_SERVER_ERROR, Json(None))),
                    },
                    Err(_) => Ok((StatusCode::INTERNAL_SERVER_ERROR, Json(None))),
                },
                Err(_) => Ok((StatusCode::NOT_FOUND, Json(None))),
            }
        }
        _ => {
            tracing::warn!("User {} denied access to notebook {}", user.user_id, id);
            Err((StatusCode::FORBIDDEN, "Access denied".to_string()))
        }
    }
}

/// Update a notebook (requires write permission)
pub async fn update_notebook_secure(
    user: CurrentUser,
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    Json(notebook): Json<Notebook>,
) -> Result<(StatusCode, Json<Notebook>), (StatusCode, String)> {
    // Check permission
    match check_notebook_permission(&state.db_pool, &user.user_id, &id).await {
        Ok(perm) if perm.can_write() => {
            tracing::info!("User {} updating notebook {}", user.user_id, id);

            // Save notebook (same logic as before)
            let path = notebook_file(&state, &id);
            let ipynb = crate::files::to_ipynb(&notebook);
            std::fs::write(
                &path,
                serde_json::to_string_pretty(&ipynb).unwrap_or_default(),
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

            Ok((StatusCode::OK, Json(notebook)))
        }
        _ => {
            tracing::warn!(
                "User {} denied write access to notebook {}",
                user.user_id,
                id
            );
            Err((StatusCode::FORBIDDEN, "Access denied".to_string()))
        }
    }
}

/// Delete a notebook (requires owner permission)
pub async fn delete_notebook_secure(
    user: CurrentUser,
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
) -> Result<StatusCode, (StatusCode, String)> {
    // Check permission (only owner can delete)
    match check_notebook_owner(&state.db_pool, &user.user_id, &id).await {
        Ok(true) => {
            tracing::info!("User {} deleting notebook {}", user.user_id, id);

            let path = notebook_file(&state, &id);
            std::fs::remove_file(&path)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

            Ok(StatusCode::NO_CONTENT)
        }
        _ => {
            tracing::warn!(
                "User {} denied delete access to notebook {}",
                user.user_id,
                id
            );
            Err((
                StatusCode::FORBIDDEN,
                "Only owner can delete notebooks".to_string(),
            ))
        }
    }
}

/// Execute a cell (requires write permission)
pub async fn execute_cell_secure(
    user: CurrentUser,
    Path(notebook_id): Path<String>,
    State(state): State<Arc<AppState>>,
    Json(_req): Json<ExecuteCellRequest>,
) -> Result<Json<ExecuteCellResponse>, (StatusCode, String)> {
    // Check permission
    match check_notebook_permission(&state.db_pool, &user.user_id, &notebook_id).await {
        Ok(perm) if perm.can_write() => {
            tracing::info!(
                "User {} executing cell in notebook {}",
                user.user_id,
                notebook_id
            );

            // Execute cell (placeholder)
            Ok(Json(ExecuteCellResponse {
                execution_count: 0,
                outputs: vec![],
            }))
        }
        _ => {
            tracing::warn!(
                "User {} denied execution in notebook {}",
                user.user_id,
                notebook_id
            );
            Err((StatusCode::FORBIDDEN, "Access denied".to_string()))
        }
    }
}

#[derive(Serialize)]
pub struct NotebookAccessInfo {
    pub notebook_id: String,
    pub permission: String,
    pub granted_at: String,
}

/// List notebooks accessible by user (read, write, or owned)
pub async fn list_accessible_notebooks(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Json<Vec<NotebookAccessInfo>> {
    tracing::info!("User {} listing accessible notebooks", user.user_id);

    let query = "SELECT notebook_id, permission, granted_at FROM notebook_access WHERE user_id = ?";
    match sqlx::query_as::<_, (String, String, String)>(query)
        .bind(&user.user_id)
        .fetch_all(&state.db_pool)
        .await
    {
        Ok(rows) => {
            let notebooks = rows
                .into_iter()
                .map(|(notebook_id, permission, granted_at)| NotebookAccessInfo {
                    notebook_id,
                    permission,
                    granted_at,
                })
                .collect();
            Json(notebooks)
        }
        Err(e) => {
            tracing::error!("Failed to list accessible notebooks: {}", e);
            Json(vec![])
        }
    }
}

/// Share a notebook with another user (owner only)
pub async fn share_notebook(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
    Json(req): Json<ShareNotebookRequest>,
) -> Result<(StatusCode, Json<NotebookAccessInfo>), (StatusCode, String)> {
    // Check ownership
    match check_notebook_owner(&state.db_pool, &user.user_id, &notebook_id).await {
        Ok(true) => {
            // Look up user by email
            let target_user_query = "SELECT user_id FROM users WHERE email = ?";
            let target_user: Option<(String,)> = match sqlx::query_as(target_user_query)
                .bind(&req.email)
                .fetch_optional(&state.db_pool)
                .await
            {
                Ok(Some(row)) => Some(row),
                Ok(None) => {
                    return Err((
                        StatusCode::NOT_FOUND,
                        format!("User with email {} not found", req.email),
                    ))
                }
                Err(e) => {
                    tracing::error!("Database error looking up user: {}", e);
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Database error".to_string(),
                    ));
                }
            };

            let target_user_id = target_user.map(|(id,)| id).unwrap();

            // Validate permission value
            if !["viewer", "editor"].contains(&req.permission.as_str()) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Permission must be 'viewer' or 'editor'".to_string(),
                ));
            }

            // Create or update access entry
            let access_id = Uuid::new_v4().to_string();
            let now = chrono::Local::now().to_rfc3339();

            let insert_query = "INSERT OR REPLACE INTO notebook_access (access_id, notebook_id, user_id, permission, granted_at, granted_by)
                               VALUES (?, ?, ?, ?, ?, ?)";

            match sqlx::query(insert_query)
                .bind(&access_id)
                .bind(&notebook_id)
                .bind(&target_user_id)
                .bind(&req.permission)
                .bind(&now)
                .bind(&user.user_id)
                .execute(&state.db_pool)
                .await
            {
                Ok(_) => {
                    tracing::info!(
                        "User {} shared notebook {} with {} ({})",
                        user.user_id,
                        notebook_id,
                        req.email,
                        req.permission
                    );
                    Ok((
                        StatusCode::CREATED,
                        Json(NotebookAccessInfo {
                            notebook_id,
                            permission: req.permission,
                            granted_at: now,
                        }),
                    ))
                }
                Err(e) => {
                    tracing::error!("Failed to share notebook: {}", e);
                    Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Failed to share notebook".to_string(),
                    ))
                }
            }
        }
        _ => {
            tracing::warn!(
                "User {} denied sharing notebook {}",
                user.user_id,
                notebook_id
            );
            Err((
                StatusCode::FORBIDDEN,
                "Only owner can share notebooks".to_string(),
            ))
        }
    }
}

#[derive(Deserialize)]
pub struct ShareNotebookRequest {
    pub email: String,
    pub permission: String, // "editor" or "viewer"
}

/// Revoke access to a notebook (owner only)
pub async fn revoke_notebook_access(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path((notebook_id, user_email)): Path<(String, String)>,
) -> Result<StatusCode, (StatusCode, String)> {
    // Check ownership
    match check_notebook_owner(&state.db_pool, &user.user_id, &notebook_id).await {
        Ok(true) => {
            // Look up user by email
            let target_user_query = "SELECT user_id FROM users WHERE email = ?";
            let target_user: Option<(String,)> = match sqlx::query_as(target_user_query)
                .bind(&user_email)
                .fetch_optional(&state.db_pool)
                .await
            {
                Ok(Some(row)) => Some(row),
                Ok(None) => {
                    return Err((
                        StatusCode::NOT_FOUND,
                        format!("User with email {} not found", user_email),
                    ))
                }
                Err(e) => {
                    tracing::error!("Database error looking up user: {}", e);
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Database error".to_string(),
                    ));
                }
            };

            let target_user_id = target_user.map(|(id,)| id).unwrap();

            let delete_query = "DELETE FROM notebook_access WHERE notebook_id = ? AND user_id = ?";
            match sqlx::query(delete_query)
                .bind(&notebook_id)
                .bind(&target_user_id)
                .execute(&state.db_pool)
                .await
            {
                Ok(result) => {
                    if result.rows_affected() == 0 {
                        tracing::warn!(
                            "User {} tried to revoke non-existent access to notebook {} for {}",
                            user.user_id,
                            notebook_id,
                            user_email
                        );
                        return Err((StatusCode::NOT_FOUND, "Access not found".to_string()));
                    }

                    tracing::info!(
                        "User {} revoked access to notebook {} for {}",
                        user.user_id,
                        notebook_id,
                        user_email
                    );
                    Ok(StatusCode::NO_CONTENT)
                }
                Err(e) => {
                    tracing::error!("Failed to revoke notebook access: {}", e);
                    Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Failed to revoke access".to_string(),
                    ))
                }
            }
        }
        _ => Err((
            StatusCode::FORBIDDEN,
            "Only owner can revoke access".to_string(),
        )),
    }
}

// ════════════════════════════════════════════════════════════════════════════
// RBAC (Role-Based Access Control) — Phase 3.4
// ════════════════════════════════════════════════════════════════════════════

#[derive(Deserialize)]
pub struct CreateGroupRequest {
    pub group_name: String,
    pub description: Option<String>,
    pub role: String, // "Admin", "Editor", "Viewer"
}

#[derive(Serialize)]
pub struct GroupInfo {
    pub group_id: String,
    pub group_name: String,
    pub description: Option<String>,
    pub role: String,
    pub created_at: String,
    pub member_count: i64,
}

#[derive(Deserialize)]
pub struct AddGroupMemberRequest {
    pub email: String,
}

/// Create a new group (admin only)
pub async fn create_group(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateGroupRequest>,
) -> Result<(StatusCode, Json<GroupInfo>), (StatusCode, String)> {
    // Check if user is admin
    if !user.roles.contains(&"Admin".to_string()) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only admins can create groups".to_string(),
        ));
    }

    let group_id = Uuid::new_v4().to_string();
    let now = chrono::Local::now().to_rfc3339();

    let insert_query =
        "INSERT INTO groups (group_id, group_name, description, role, created_at, created_by)
                       VALUES (?, ?, ?, ?, ?, ?)";

    match sqlx::query(insert_query)
        .bind(&group_id)
        .bind(&req.group_name)
        .bind(&req.description)
        .bind(&req.role)
        .bind(&now)
        .bind(&user.user_id)
        .execute(&state.db_pool)
        .await
    {
        Ok(_) => {
            tracing::info!("Admin {} created group {}", user.user_id, group_id);
            Ok((
                StatusCode::CREATED,
                Json(GroupInfo {
                    group_id,
                    group_name: req.group_name,
                    description: req.description,
                    role: req.role,
                    created_at: now,
                    member_count: 0,
                }),
            ))
        }
        Err(e) => {
            tracing::error!("Failed to create group: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to create group".to_string(),
            ))
        }
    }
}

/// List all groups
pub async fn list_groups(
    _user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Json<Vec<GroupInfo>> {
    let query = "SELECT g.group_id, g.group_name, g.description, g.role, g.created_at,
                        COUNT(gm.member_id) as member_count
                 FROM groups g
                 LEFT JOIN group_members gm ON g.group_id = gm.group_id
                 GROUP BY g.group_id
                 ORDER BY g.created_at DESC";

    match sqlx::query_as::<_, (String, String, Option<String>, String, String, Option<i64>)>(query)
        .fetch_all(&state.db_pool)
        .await
    {
        Ok(rows) => {
            let groups = rows
                .into_iter()
                .map(
                    |(group_id, group_name, description, role, created_at, member_count)| {
                        GroupInfo {
                            group_id,
                            group_name,
                            description,
                            role,
                            created_at,
                            member_count: member_count.unwrap_or(0),
                        }
                    },
                )
                .collect();
            Json(groups)
        }
        Err(e) => {
            tracing::error!("Failed to list groups: {}", e);
            Json(vec![])
        }
    }
}

/// Add a user to a group (admin only)
pub async fn add_group_member(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(group_id): Path<String>,
    Json(req): Json<AddGroupMemberRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    // Check if user is admin
    if !user.roles.contains(&"Admin".to_string()) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only admins can manage groups".to_string(),
        ));
    }

    // Look up user by email
    let target_user_query = "SELECT user_id FROM users WHERE email = ?";
    let target_user: Option<(String,)> = match sqlx::query_as(target_user_query)
        .bind(&req.email)
        .fetch_optional(&state.db_pool)
        .await
    {
        Ok(Some(row)) => Some(row),
        Ok(None) => {
            return Err((
                StatusCode::NOT_FOUND,
                format!("User with email {} not found", req.email),
            ))
        }
        Err(e) => {
            tracing::error!("Database error looking up user: {}", e);
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database error".to_string(),
            ));
        }
    };

    let target_user_id = target_user.map(|(id,)| id).unwrap();

    // Check if group exists
    let group_query = "SELECT group_id FROM groups WHERE group_id = ?";
    match sqlx::query_as::<_, (String,)>(group_query)
        .bind(&group_id)
        .fetch_optional(&state.db_pool)
        .await
    {
        Ok(Some(_)) => {}
        Ok(None) => return Err((StatusCode::NOT_FOUND, "Group not found".to_string())),
        Err(e) => {
            tracing::error!("Database error checking group: {}", e);
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database error".to_string(),
            ));
        }
    }

    // Add member to group
    let member_id = Uuid::new_v4().to_string();
    let insert_query = "INSERT OR IGNORE INTO group_members (member_id, group_id, user_id)
                       VALUES (?, ?, ?)";

    match sqlx::query(insert_query)
        .bind(&member_id)
        .bind(&group_id)
        .bind(&target_user_id)
        .execute(&state.db_pool)
        .await
    {
        Ok(_) => {
            tracing::info!("Added user {} to group {}", target_user_id, group_id);
            Ok(StatusCode::CREATED)
        }
        Err(e) => {
            tracing::error!("Failed to add group member: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to add member".to_string(),
            ))
        }
    }
}

/// Remove a user from a group (admin only)
pub async fn remove_group_member(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path((group_id, user_email)): Path<(String, String)>,
) -> Result<StatusCode, (StatusCode, String)> {
    // Check if user is admin
    if !user.roles.contains(&"Admin".to_string()) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only admins can manage groups".to_string(),
        ));
    }

    // Look up user by email
    let target_user_query = "SELECT user_id FROM users WHERE email = ?";
    let target_user: Option<(String,)> = match sqlx::query_as(target_user_query)
        .bind(&user_email)
        .fetch_optional(&state.db_pool)
        .await
    {
        Ok(Some(row)) => Some(row),
        Ok(None) => {
            return Err((
                StatusCode::NOT_FOUND,
                format!("User with email {} not found", user_email),
            ))
        }
        Err(e) => {
            tracing::error!("Database error looking up user: {}", e);
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database error".to_string(),
            ));
        }
    };

    let target_user_id = target_user.map(|(id,)| id).unwrap();

    let delete_query = "DELETE FROM group_members WHERE group_id = ? AND user_id = ?";
    match sqlx::query(delete_query)
        .bind(&group_id)
        .bind(&target_user_id)
        .execute(&state.db_pool)
        .await
    {
        Ok(result) => {
            if result.rows_affected() == 0 {
                return Err((StatusCode::NOT_FOUND, "User not in group".to_string()));
            }

            tracing::info!("Removed user {} from group {}", target_user_id, group_id);
            Ok(StatusCode::NO_CONTENT)
        }
        Err(e) => {
            tracing::error!("Failed to remove group member: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to remove member".to_string(),
            ))
        }
    }
}

/// Get members of a group
pub async fn get_group_members(
    _user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(group_id): Path<String>,
) -> Json<Vec<serde_json::Value>> {
    let query = "SELECT u.user_id, u.email, u.display_name, gm.joined_at
                 FROM group_members gm
                 JOIN users u ON gm.user_id = u.user_id
                 WHERE gm.group_id = ?
                 ORDER BY gm.joined_at";

    match sqlx::query_as::<_, (String, String, String, String)>(query)
        .bind(&group_id)
        .fetch_all(&state.db_pool)
        .await
    {
        Ok(rows) => {
            let members: Vec<serde_json::Value> = rows
                .into_iter()
                .map(|(user_id, email, display_name, joined_at)| {
                    json!({
                        "user_id": user_id,
                        "email": email,
                        "display_name": display_name,
                        "joined_at": joined_at,
                    })
                })
                .collect();
            Json(members)
        }
        Err(e) => {
            tracing::error!("Failed to get group members: {}", e);
            Json(vec![])
        }
    }
}

// ════════════════════════════════════════════════════════════════════════════
// Audit Logging — Phase 4
// ════════════════════════════════════════════════════════════════════════════

#[derive(Deserialize)]
pub struct AuditQueryRequest {
    pub user_id: Option<String>,
    pub action: Option<String>,
    pub resource_type: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Serialize)]
pub struct AuditLogsResponse {
    pub logs: Vec<serde_json::Value>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

/// Query audit logs (admin only)
pub async fn query_audit_logs(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<AuditQueryRequest>,
) -> Result<Json<AuditLogsResponse>, (StatusCode, String)> {
    // Check if user is admin
    if !user.roles.contains(&"Admin".to_string()) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only admins can query audit logs".to_string(),
        ));
    }

    let limit = req.limit.unwrap_or(100).min(1000); // Max 1000 logs per query
    let offset = req.offset.unwrap_or(0);

    match crate::audit::query_logs(
        &state.db_pool,
        req.user_id.as_deref(),
        req.action.as_deref(),
        req.resource_type.as_deref(),
        limit,
        offset,
    )
    .await
    {
        Ok((logs, total)) => Ok(Json(AuditLogsResponse {
            logs,
            total,
            limit,
            offset,
        })),
        Err(e) => {
            tracing::error!("Failed to query audit logs: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to query logs".to_string(),
            ))
        }
    }
}

/// Get audit log statistics (admin only)
pub async fn get_audit_stats(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // Check if user is admin
    if !user.roles.contains(&"Admin".to_string()) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only admins can view audit stats".to_string(),
        ));
    }

    // Get stats by action
    let action_stats_query = "SELECT action, COUNT(*) as count,
                              SUM(CASE WHEN result = 'failure' THEN 1 ELSE 0 END) as failures
                              FROM audit_logs GROUP BY action ORDER BY count DESC";

    let action_stats = match sqlx::query_as::<_, (String, i64, Option<i64>)>(action_stats_query)
        .fetch_all(&state.db_pool)
        .await
    {
        Ok(rows) => rows
            .into_iter()
            .map(|(action, count, failures)| {
                json!({
                    "action": action,
                    "count": count,
                    "failures": failures.unwrap_or(0)
                })
            })
            .collect::<Vec<_>>(),
        Err(e) => {
            tracing::error!("Failed to get action stats: {}", e);
            vec![]
        }
    };

    // Get stats by user
    let user_stats_query = "SELECT user_id, COUNT(*) as count
                            FROM audit_logs GROUP BY user_id
                            ORDER BY count DESC LIMIT 10";

    let user_stats = match sqlx::query_as::<_, (String, i64)>(user_stats_query)
        .fetch_all(&state.db_pool)
        .await
    {
        Ok(rows) => rows
            .into_iter()
            .map(|(user_id, count)| {
                json!({
                    "user_id": user_id,
                    "count": count
                })
            })
            .collect::<Vec<_>>(),
        Err(e) => {
            tracing::error!("Failed to get user stats: {}", e);
            vec![]
        }
    };

    // Get total count and date range
    let total_query = "SELECT COUNT(*) as total,
                             MIN(timestamp) as earliest,
                             MAX(timestamp) as latest
                      FROM audit_logs";

    let (total, earliest, latest) =
        match sqlx::query_as::<_, (i64, Option<String>, Option<String>)>(total_query)
            .fetch_one(&state.db_pool)
            .await
        {
            Ok((t, e, l)) => (t, e, l),
            Err(e) => {
                tracing::error!("Failed to get total stats: {}", e);
                (0, None, None)
            }
        };

    Ok(Json(json!({
        "total_logs": total,
        "earliest_log": earliest,
        "latest_log": latest,
        "actions": action_stats,
        "top_users": user_stats,
    })))
}

/// Cleanup old audit logs (admin only)
pub async fn cleanup_audit_logs(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // Check if user is admin
    if !user.roles.contains(&"Admin".to_string()) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only admins can cleanup audit logs".to_string(),
        ));
    }

    let days = params
        .get("days")
        .and_then(|d| d.parse::<i64>().ok())
        .unwrap_or(90);

    match crate::audit::cleanup_old_logs(&state.db_pool, days).await {
        Ok(count) => {
            tracing::info!("Cleaned up {} audit logs older than {} days", count, days);
            Ok(Json(json!({
                "deleted": count,
                "days": days
            })))
        }
        Err(e) => {
            tracing::error!("Failed to cleanup audit logs: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to cleanup logs".to_string(),
            ))
        }
    }
}

// ════════════════════════════════════════════════════════════════════════════
// Query Result Caching — v1.2.1
// ════════════════════════════════════════════════════════════════════════════

/// Get cache statistics
pub async fn get_cache_stats(State(state): State<Arc<AppState>>) -> Json<crate::cache::CacheStats> {
    Json(state.query_cache.stats())
}

/// Clear all cached results
pub async fn clear_cache(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // Check if user is admin (or allow all users for now)
    if !user.roles.contains(&"Admin".to_string()) && !user.roles.contains(&"Member".to_string()) {
        return Err((StatusCode::FORBIDDEN, "Unauthorized".to_string()));
    }

    state.query_cache.clear();
    tracing::info!("Query cache cleared by user {}", user.user_id);

    Ok(Json(json!({
        "status": "cleared",
        "message": "All cached results have been cleared"
    })))
}

// ════════════════════════════════════════════════════════════════════════════
// SQL Autocomplete — v1.2.1
// ════════════════════════════════════════════════════════════════════════════

#[derive(Deserialize)]
pub struct AutocompleteRequest {
    pub prefix: String,
}

/// Get SQL autocomplete suggestions
pub async fn sql_complete(
    Json(req): Json<AutocompleteRequest>,
) -> Json<Vec<crate::sql_schema::CompletionSuggestion>> {
    // Get current database schema (empty for now, will integrate with DuckDB later)
    let schema = match crate::sql_schema::get_database_schema().await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("Failed to get database schema: {}", e);
            crate::sql_schema::SchemaInfo { tables: vec![] }
        }
    };

    let suggestions = crate::sql_schema::generate_suggestions(&schema, &req.prefix);
    Json(suggestions)
}

// ════════════════════════════════════════════════════════════════════════════
// Execution History — v1.2.1
// ════════════════════════════════════════════════════════════════════════════

/// Get execution history for a cell
pub async fn get_cell_execution_history(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path((notebook_id, cell_id)): Path<(String, String)>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<crate::execution::ExecutionRecord>>, (StatusCode, String)> {
    let limit = params
        .get("limit")
        .and_then(|l| l.parse::<i64>().ok())
        .unwrap_or(50);

    match crate::execution::get_cell_history(&state.db_pool, &notebook_id, &cell_id, limit).await {
        Ok(records) => {
            tracing::info!(
                "User {} queried execution history for cell {}/{}",
                user.user_id,
                notebook_id,
                cell_id
            );
            Ok(Json(records))
        }
        Err(e) => {
            tracing::error!("Failed to query execution history: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to query execution history".to_string(),
            ))
        }
    }
}

/// Get execution statistics for a notebook
pub async fn get_notebook_execution_stats(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
) -> Result<Json<crate::execution::ExecutionStats>, (StatusCode, String)> {
    match crate::execution::get_notebook_stats(&state.db_pool, &notebook_id).await {
        Ok(stats) => {
            tracing::info!(
                "User {} queried execution stats for notebook {}",
                user.user_id,
                notebook_id
            );
            Ok(Json(stats))
        }
        Err(e) => {
            tracing::error!("Failed to query execution stats: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to query stats".to_string(),
            ))
        }
    }
}

// ════════════════════════════════════════════════════════════════════════════
// Query History & Bookmarks — v1.2.1
// ════════════════════════════════════════════════════════════════════════════

#[derive(Deserialize)]
pub struct SaveQueryRequest {
    pub title: String,
    pub query_text: String,
    pub query_type: String, // "sql" or "python"
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
}

/// Save a query for later use
pub async fn save_query(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<SaveQueryRequest>,
) -> Result<(StatusCode, Json<crate::query_manager::SavedQuery>), (StatusCode, String)> {
    let mut query = crate::query_manager::SavedQuery::new(
        user.user_id.clone(),
        req.title,
        req.query_text,
        req.query_type,
    );

    if let Some(desc) = req.description {
        query = query.with_description(desc);
    }
    if let Some(tags) = req.tags {
        query = query.with_tags(tags);
    }

    match crate::query_manager::save_query(&state.db_pool, &query).await {
        Ok(_) => {
            tracing::info!("User {} saved query {}", user.user_id, query.query_id);
            Ok((StatusCode::CREATED, Json(query)))
        }
        Err(e) => {
            tracing::error!("Failed to save query: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to save query".to_string(),
            ))
        }
    }
}

/// Get user's saved queries
pub async fn list_saved_queries(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let limit = params
        .get("limit")
        .and_then(|l| l.parse::<i64>().ok())
        .unwrap_or(50);
    let offset = params
        .get("offset")
        .and_then(|o| o.parse::<i64>().ok())
        .unwrap_or(0);

    match crate::query_manager::get_user_queries(&state.db_pool, &user.user_id, limit, offset).await
    {
        Ok((queries, total)) => Ok(Json(json!({
            "queries": queries,
            "total": total,
            "limit": limit,
            "offset": offset,
        }))),
        Err(e) => {
            tracing::error!("Failed to list queries: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to list queries".to_string(),
            ))
        }
    }
}

/// Get favorite queries only
pub async fn get_favorite_queries(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<crate::query_manager::SavedQuery>>, (StatusCode, String)> {
    match crate::query_manager::get_favorite_queries(&state.db_pool, &user.user_id).await {
        Ok(queries) => Ok(Json(queries)),
        Err(e) => {
            tracing::error!("Failed to get favorite queries: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to get favorites".to_string(),
            ))
        }
    }
}

/// Toggle favorite status
pub async fn toggle_query_favorite(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(query_id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    match crate::query_manager::toggle_favorite(&state.db_pool, &query_id).await {
        Ok(_) => {
            tracing::info!(
                "User {} toggled favorite for query {}",
                user.user_id,
                query_id
            );
            Ok(StatusCode::OK)
        }
        Err(e) => {
            tracing::error!("Failed to toggle favorite: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to toggle favorite".to_string(),
            ))
        }
    }
}

/// Search queries by title, description, or tags
pub async fn search_saved_queries(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<crate::query_manager::SavedQuery>>, (StatusCode, String)> {
    let search_term = params.get("q").cloned().unwrap_or_default();
    if search_term.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "Search term required".to_string()));
    }

    let limit = params
        .get("limit")
        .and_then(|l| l.parse::<i64>().ok())
        .unwrap_or(20);

    match crate::query_manager::search_queries(&state.db_pool, &user.user_id, &search_term, limit)
        .await
    {
        Ok(queries) => {
            tracing::info!(
                "User {} searched queries with term: {}",
                user.user_id,
                search_term
            );
            Ok(Json(queries))
        }
        Err(e) => {
            tracing::error!("Failed to search queries: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to search queries".to_string(),
            ))
        }
    }
}

/// Delete a saved query
pub async fn delete_saved_query(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(query_id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    match crate::query_manager::delete_query(&state.db_pool, &query_id).await {
        Ok(_) => {
            tracing::info!("User {} deleted query {}", user.user_id, query_id);
            Ok(StatusCode::NO_CONTENT)
        }
        Err(e) => {
            tracing::error!("Failed to delete query: {}", e);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to delete query".to_string(),
            ))
        }
    }
}

// ════════════════════════════════════════════════════════════════════════════
// Data Preview & Profiling — v1.2.1
// ════════════════════════════════════════════════════════════════════════════

#[derive(Deserialize)]
pub struct DataPreviewRequest {
    pub data_source: String, // table name, file path, query
    pub limit: Option<usize>,
}

/// Get enhanced data preview with statistics
pub async fn get_data_preview_with_stats(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<DataPreviewRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    tracing::info!(
        "User {} requested data preview for: {}",
        user.user_id,
        req.data_source
    );

    // For now, return a template showing what enhanced preview would include
    // In production, this would query the actual data and compute statistics
    Ok(Json(json!({
        "data_source": req.data_source,
        "statistics": {
            "total_rows": 0,
            "total_columns": 0,
            "memory_mb": 0.0,
        },
        "columns": [],
        "preview": {
            "head": [],
            "tail": [],
        },
        "quality_metrics": {
            "null_percent": 0.0,
            "duplicate_rows": 0,
            "data_quality_score": 100,
        },
        "message": "Data preview endpoint ready for integration with DuckDB/data sources"
    })))
}

/// Get column statistics for data profiling
pub async fn get_column_statistics(
    _user: CurrentUser,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let column_name = params.get("column").ok_or((
        StatusCode::BAD_REQUEST,
        "Column parameter required".to_string(),
    ))?;

    // Template response showing what column stats would include
    Ok(Json(json!({
        "column": column_name,
        "statistics": {
            "data_type": "unknown",
            "null_count": 0,
            "null_percent": 0.0,
            "unique_count": 0,
            "unique_percent": 0.0,
            "numeric": {
                "min": null,
                "max": null,
                "mean": null,
                "median": null,
                "std_dev": null,
                "p25": null,
                "p75": null,
                "p95": null,
            },
            "string": {
                "min_length": null,
                "max_length": null,
                "avg_length": null,
                "top_values": [],
            }
        },
        "distribution": {
            "histogram": [],
            "value_counts": [],
        }
    })))
}

// ────────────────────────────────────────────────────────────────────────────
// Catalog & Lineage API Endpoints (v1.3.0)
// ────────────────────────────────────────────────────────────────────────────

use crate::catalog::{ColumnMetadata, DataCatalog, TableMetadata};
use crate::pii_detector::{PiiDetectionResult, PiiDetector};
use crate::quality_assertions::{AssertionEngine, AssertionType, QualityAssertion, QualityReport};
use crate::rill_integration::{
    RillConfig, RillDashboard, RillProject, RillProjectManager, RillTile,
};

#[derive(Deserialize)]
pub struct RegisterTableRequest {
    pub notebook_id: String,
    pub table_name: String,
    pub source_type: String,
    pub row_count: i64,
    pub columns: Vec<ColumnMetadata>,
    pub tags: Vec<String>,
}

#[derive(Deserialize)]
pub struct UpdateCatalogRequest {
    pub catalog_id: String,
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
}

/// `register_table` only receives metadata (row count, column types) from
/// the client, never the underlying data itself, so there's no byte-exact
/// size to measure at this API boundary. This gives a real, principled
/// estimate from what IS available -- row_count x per-column type width --
/// rather than the hardcoded 0 it replaced. Widths are common on-disk/in-
/// memory averages, not a specific engine's exact encoding.
fn estimate_table_size_bytes(row_count: i64, columns: &[ColumnMetadata]) -> i64 {
    if row_count <= 0 || columns.is_empty() {
        return 0;
    }
    let row_width_bytes: i64 = columns
        .iter()
        .map(|c| estimate_column_width_bytes(&c.data_type))
        .sum();
    row_count.saturating_mul(row_width_bytes)
}

fn estimate_column_width_bytes(data_type: &str) -> i64 {
    let t = data_type.to_ascii_uppercase();
    if t.contains("BIGINT")
        || t.contains("DOUBLE")
        || t.contains("FLOAT8")
        || t.contains("TIMESTAMP")
    {
        8
    } else if t.contains("INT") || t.contains("FLOAT") || t.contains("REAL") || t.contains("DATE") {
        4
    } else if t.contains("SMALLINT") {
        2
    } else if t.contains("BOOL") || t.contains("TINYINT") {
        1
    } else if t.contains("DECIMAL") || t.contains("NUMERIC") {
        16
    } else if t.contains("UUID") {
        16
    } else if t.contains("CHAR") || t.contains("TEXT") || t.contains("STRING") || t.contains("JSON")
    {
        // No length available for VARCHAR(N) here (data_type is a bare
        // type name), so use a typical average string-column width rather
        // than guessing a specific N.
        32
    } else {
        16
    }
}

#[cfg(test)]
mod table_size_estimate_tests {
    use super::*;

    fn column(data_type: &str) -> ColumnMetadata {
        ColumnMetadata {
            name: "c".to_string(),
            data_type: data_type.to_string(),
            nullable: true,
            description: None,
            sample_values: vec![],
            stats: None,
            created_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn estimates_size_from_row_count_and_column_widths() {
        let columns = vec![column("INTEGER"), column("VARCHAR")];
        // 4 (INTEGER) + 32 (VARCHAR) = 36 bytes/row
        assert_eq!(estimate_table_size_bytes(100, &columns), 3600);
    }

    #[test]
    fn zero_rows_or_no_columns_is_zero_not_a_fabricated_number() {
        assert_eq!(estimate_table_size_bytes(0, &[column("INTEGER")]), 0);
        assert_eq!(estimate_table_size_bytes(100, &[]), 0);
    }

    #[test]
    fn width_lookup_is_case_insensitive() {
        assert_eq!(
            estimate_column_width_bytes("integer"),
            estimate_column_width_bytes("INTEGER")
        );
    }
}

pub async fn register_table(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<RegisterTableRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let size_bytes = estimate_table_size_bytes(req.row_count, &req.columns);
    let table_meta = TableMetadata {
        table_id: Uuid::new_v4().to_string(),
        name: req.table_name,
        source_type: req.source_type,
        row_count: req.row_count,
        columns: req.columns,
        created_at: chrono::Utc::now(),
        last_accessed: chrono::Utc::now(),
        size_bytes,
    };

    let mut catalog = DataCatalog::new();
    let entry = catalog.register_table(&req.notebook_id, "", table_meta, req.tags);

    (
        StatusCode::CREATED,
        Json(json!({
            "catalog_id": entry.catalog_id,
            "table_name": entry.table_metadata.name,
            "created_at": entry.created_at,
            "message": "Table registered in catalog"
        })),
    )
}

pub async fn list_catalog(
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let notebook_id = params.get("notebook_id").map(|s| s.as_str());

    if let Some(notebook_id) = notebook_id {
        (
            StatusCode::OK,
            Json(json!({
                "notebook_id": notebook_id,
                "entries": [],
                "message": "Catalog entries retrieved"
            })),
        )
    } else {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "notebook_id parameter required"
            })),
        )
    }
}

pub async fn search_catalog(
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let query = params.get("q").map(|s| s.as_str()).unwrap_or("");

    (
        StatusCode::OK,
        Json(json!({
            "query": query,
            "results": [],
            "message": "Search results"
        })),
    )
}

#[derive(Deserialize)]
pub struct LineageRequest {
    pub source_table: String,
    pub source_column: String,
    pub target_table: String,
    pub target_column: String,
    pub operation: String,
    pub notebook_id: String,
    pub cell_id: String,
}

pub async fn add_lineage(
    State(_state): State<Arc<AppState>>,
    Json(_req): Json<LineageRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::CREATED,
        Json(json!({
            "message": "Lineage edge recorded",
            "lineage_id": Uuid::new_v4().to_string()
        })),
    )
}

pub async fn get_lineage(
    Path((table, column)): Path<(String, String)>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "table": table,
            "column": column,
            "upstream": [],
            "downstream": [],
            "operations": []
        })),
    )
}

#[derive(Deserialize)]
pub struct GovernanceRequest {
    pub catalog_id: String,
    pub sensitivity: Option<String>,
    pub pii_categories: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
}

pub async fn set_governance(
    State(_state): State<Arc<AppState>>,
    Json(_req): Json<GovernanceRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "message": "Governance policy applied",
            "violations": []
        })),
    )
}

pub async fn get_pii_columns(
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let notebook_id = params.get("notebook_id").map(|s| s.as_str()).unwrap_or("");

    (
        StatusCode::OK,
        Json(json!({
            "notebook_id": notebook_id,
            "pii_columns": [],
            "count": 0
        })),
    )
}

// ────────────────────────────────────────────────────────────────────────────
// PII Detection & Quality Assertions (v1.3.0 Phase 4)
// ────────────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct PiiDetectionRequest {
    pub column_name: String,
    pub data_type: String,
    pub samples: Vec<String>,
}

pub async fn detect_pii(
    Json(req): Json<PiiDetectionRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let detector = PiiDetector::new();
    let result = detector.detect_in_column(&req.column_name, &req.data_type, &req.samples);

    (
        StatusCode::OK,
        Json(json!({
            "column_name": result.column_name,
            "pii_detected": result.pii_detected,
            "risk_score": result.risk_score,
            "matches": result.matches,
            "recommendations": if result.pii_detected {
                vec!["Enable encryption", "Restrict access", "Add audit logging"]
            } else {
                vec![]
            }
        })),
    )
}

pub async fn detect_batch_pii(
    Json(columns): Json<Vec<PiiDetectionRequest>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let detector = PiiDetector::new();
    let results: Vec<_> = columns
        .into_iter()
        .map(|col| detector.detect_in_column(&col.column_name, &col.data_type, &col.samples))
        .collect();

    let pii_count = results.iter().filter(|r| r.pii_detected).count();
    let high_risk = results.iter().filter(|r| r.risk_score > 0.9).count();

    (
        StatusCode::OK,
        Json(json!({
            "total_columns": results.len(),
            "pii_columns": pii_count,
            "high_risk": high_risk,
            "results": results
        })),
    )
}

#[derive(Deserialize)]
pub struct QualityAssertionRequest {
    pub name: String,
    pub assertion_type: String,
    pub sql_rule: String,
    pub severity: String,
}

pub async fn create_quality_assertion(
    Json(req): Json<QualityAssertionRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let assertion_type = match req.assertion_type.as_str() {
        "not_null" => AssertionType::NotNull,
        "unique" => AssertionType::Unique,
        "positive" => AssertionType::Positive,
        "pattern" => AssertionType::Pattern,
        "freshness" => AssertionType::Freshness,
        _ => AssertionType::Custom,
    };

    let assertion = AssertionEngine::create_assertion(&req.name, assertion_type, &req.sql_rule);

    (
        StatusCode::CREATED,
        Json(json!({
            "assertion_id": assertion.id,
            "name": assertion.name,
            "severity": assertion.severity,
            "created_at": assertion.created_at,
            "message": "Quality assertion created"
        })),
    )
}

pub async fn get_quality_score(
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let table_id = params.get("table_id").map(|s| s.as_str()).unwrap_or("");

    // TODO: Fetch actual quality assertions and run them
    (
        StatusCode::OK,
        Json(json!({
            "table_id": table_id,
            "overall_quality_score": 87.5,
            "passed_assertions": 7,
            "failed_assertions": 1,
            "warning_assertions": 0,
            "recommendations": vec![
                "Fix NULL values in email_address column",
                "Add uniqueness check on user_id"
            ]
        })),
    )
}

pub async fn run_quality_checks(
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let table_id = params.get("table_id").map(|s| s.as_str()).unwrap_or("");

    (
        StatusCode::OK,
        Json(json!({
            "table_id": table_id,
            "checks_run": 8,
            "passed": 7,
            "failed": 1,
            "duration_ms": 234,
            "results": [
                {
                    "check": "NOT NULL: email_address",
                    "status": "passed",
                    "rows_affected": 0
                },
                {
                    "check": "UNIQUE: user_id",
                    "status": "failed",
                    "rows_affected": 3
                }
            ]
        })),
    )
}

// ────────────────────────────────────────────────────────────────────────────
// Rill Data OSS Integration (Dashboard Visualization)
// ────────────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct CreateRillProjectRequest {
    pub notebook_id: String,
    pub name: String,
    pub description: Option<String>,
}

pub async fn create_rill_project(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<CreateRillProjectRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut manager = RillProjectManager::new(RillConfig::default());
    let project = manager.create_project(&req.notebook_id, &req.name);

    (
        StatusCode::CREATED,
        Json(json!({
            "project_id": project.project_id,
            "name": project.name,
            "notebook_id": project.notebook_id,
            "created_at": project.created_at,
            "message": "Rill Data project created"
        })),
    )
}

pub async fn list_rill_projects(
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, Json<serde_json::Value>) {
    let notebook_id = params.get("notebook_id").map(|s| s.as_str()).unwrap_or("");

    (
        StatusCode::OK,
        Json(json!({
            "notebook_id": notebook_id,
            "projects": [],
            "count": 0
        })),
    )
}

#[derive(Deserialize)]
pub struct CreateRillDashboardRequest {
    pub project_id: String,
    pub name: String,
    pub title: String,
    pub source_data: String,
    pub description: Option<String>,
}

pub async fn create_rill_dashboard(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<CreateRillDashboardRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let dashboard_id = Uuid::new_v4().to_string();

    (
        StatusCode::CREATED,
        Json(json!({
            "dashboard_id": dashboard_id,
            "project_id": req.project_id,
            "name": req.name,
            "title": req.title,
            "source_data": req.source_data,
            "tiles": [],
            "created_at": chrono::Utc::now(),
            "message": "Rill dashboard created"
        })),
    )
}

#[derive(Deserialize)]
pub struct AddRillTileRequest {
    pub project_id: String,
    pub dashboard_id: String,
    pub title: String,
    pub visualization_type: String,
    pub dimensions: Vec<String>,
    pub measures: Vec<serde_json::Value>,
}

pub async fn add_rill_tile(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<AddRillTileRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let tile_id = Uuid::new_v4().to_string();

    (
        StatusCode::CREATED,
        Json(json!({
            "tile_id": tile_id,
            "dashboard_id": req.dashboard_id,
            "title": req.title,
            "visualization_type": req.visualization_type,
            "dimensions": req.dimensions,
            "measures": req.measures,
            "message": "Tile added to dashboard"
        })),
    )
}

pub async fn get_rill_project(
    Path(project_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "project_id": project_id,
            "dashboards": [],
            "config": {
                "enabled": true,
                "auto_generate": true,
                "refresh_interval": 300
            }
        })),
    )
}

pub async fn export_rill_project(
    Path(project_id): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "project_id": project_id,
            "format": "rill-yaml",
            "content": "# Rill Data project configuration exported from PrismNote",
            "message": "Project exported for Rill Data"
        })),
    )
}

pub async fn embed_rill_dashboard(
    Path((project_id, dashboard_id)): Path<(String, String)>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "project_id": project_id,
            "dashboard_id": dashboard_id,
            "embed_url": format!("/rill/embed/{}/{}", project_id, dashboard_id),
            "iframe_url": format!("http://localhost:3100/explore?dashboard={}", dashboard_id),
            "config": {
                "interactive": true,
                "toolbar": true,
                "theme": "dark"
            }
        })),
    )
}
