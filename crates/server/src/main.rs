mod accounts;
mod ai;
mod ai_training;
mod airflow_integration;
mod api;
mod audit;
mod cache;
mod catalog;
mod cell_executor;
mod cloud_storage;
mod cloud_warehouse;
mod data_profiler;
mod db;
mod dbt_integration;
mod docker_executor;
mod enterprise_auth;
mod execution;
mod execution_pipeline;
mod file_manager;
mod files;
mod github_integration;
mod governance;
mod integrations;
mod jobs;
mod k8s_deployment;
mod kernel;
mod library_advisor;
mod lineage;
mod middleware;
mod models;
mod output_renderer;
mod pii_detector;
mod platform;
mod quality_assertions;
mod query_manager;
mod query_validator;
mod rbac;
mod realtime_collab;
mod records;
mod rill_integration;
mod scheduler;
mod session;
mod spark_manager;
mod sql_executor;
mod sql_schema;
mod versioning;
mod workspace;
mod ws;

use axum::{
    extract::DefaultBodyLimit,
    http::{header, StatusCode, Uri},
    response::IntoResponse,
    routing::{delete, get, post, put},
    Router,
};
use rust_embed::RustEmbed;
use std::net::SocketAddr;
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

// The built frontend is embedded into the binary so a single downloaded
// executable is fully self-contained (no ./frontend/dist on disk required).
// `allow_missing` lets a pure-backend `cargo build` succeed even when
// `frontend/dist` hasn't been produced yet (e.g. backend-only development).
// The documented `make build` / `make dev` targets always build the
// frontend first, so production builds still get a fully self-contained
// binary; this is just a safety net for `cargo build` run directly.
#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
#[allow_missing = true]
struct Assets;

async fn static_handler(uri: Uri) -> impl IntoResponse {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    match Assets::get(path) {
        Some(content) => (
            [(
                header::CONTENT_TYPE,
                content.metadata.mimetype().to_string(),
            )],
            content.data.into_owned(),
        )
            .into_response(),
        // SPA fallback: serve index.html for unknown non-asset routes.
        None => match Assets::get("index.html") {
            Some(c) => (
                [(header::CONTENT_TYPE, "text/html".to_string())],
                c.data.into_owned(),
            )
                .into_response(),
            None => (StatusCode::NOT_FOUND, "not found").into_response(),
        },
    }
}
use sqlx::SqlitePool;
use tracing_subscriber;

pub struct AppState {
    notebooks_dir: String,
    /// Runtime-mutable so AI settings saved from the UI take effect immediately.
    ai_engine: tokio::sync::RwLock<Option<Arc<ai::AIEngine>>>,
    /// Where the AI config is persisted (so it survives restarts).
    ai_config_path: String,
    /// One kernel per notebook (plus a job:<id> slot per job and a fixed
    /// system slot for one-shot connection queries) -- see
    /// kernel::KernelRegistry for why this replaced a single shared kernel.
    kernels: kernel::KernelRegistry,
    /// Saved notebooks that run as a unit (optionally scheduled), Airflow-style.
    jobs: tokio::sync::Mutex<Vec<jobs::Job>>,
    /// Live cell output stream (JSON {cell_id, text}) broadcast to WebSocket
    /// clients. Purely additive — the HTTP response is still authoritative.
    stream_tx: tokio::sync::broadcast::Sender<String>,
    /// SQLite database pool for auth, sessions, notebooks, sharing
    pub db_pool: SqlitePool,
    /// Query result cache (v1.2.1)
    pub query_cache: cache::QueryCache,
    /// Real GitHub notebook backup/sync via the Contents API.
    pub github: tokio::sync::RwLock<github_integration::GitHubManager>,
    /// Real cloud-storage clients (S3/GCS/Azure Blob/Google Drive).
    pub cloud_storage: tokio::sync::RwLock<cloud_storage::CloudStorageManager>,
}

const DEFAULT_PORT: u16 = 8000;

const USAGE: &str = "\
Usage: prismnote [--port <PORT>]

Starts the PrismNote notebook server on http://127.0.0.1:<PORT>.

Options:
  -p, --port <PORT>  Port to listen on (default 8000; env PRISMNOTE_PORT)
  -V, --version      Print the version and exit
  -h, --help         Print this help and exit

The server always binds to the loopback interface.";

/// What the command line asks the binary to do.
#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Serve { port: u16 },
    PrintVersion,
    PrintHelp,
}

fn parse_port(value: &str) -> Result<u16, String> {
    match value.parse::<u16>() {
        Ok(0) | Err(_) => Err(format!("invalid port '{value}': expected 1-65535")),
        Ok(port) => Ok(port),
    }
}

/// Parse CLI arguments (without the program name). An explicit `--port`
/// overrides `PRISMNOTE_PORT`, which overrides the default.
fn parse_cli<I: IntoIterator<Item = String>>(
    args: I,
    env_port: Option<&str>,
) -> Result<CliAction, String> {
    let mut port = match env_port {
        Some(v) if !v.is_empty() => parse_port(v).map_err(|e| format!("PRISMNOTE_PORT: {e}"))?,
        _ => DEFAULT_PORT,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-V" | "--version" => return Ok(CliAction::PrintVersion),
            "-h" | "--help" => return Ok(CliAction::PrintHelp),
            "-p" | "--port" => {
                let value = args
                    .next()
                    .ok_or_else(|| format!("{arg} requires a value"))?;
                port = parse_port(&value)?;
            }
            other => match other.strip_prefix("--port=") {
                Some(value) => port = parse_port(value)?,
                None => return Err(format!("unrecognized argument '{other}'")),
            },
        }
    }
    Ok(CliAction::Serve { port })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let env_port = std::env::var("PRISMNOTE_PORT").ok();
    let port = match parse_cli(std::env::args().skip(1), env_port.as_deref()) {
        Ok(CliAction::Serve { port }) => port,
        Ok(CliAction::PrintVersion) => {
            println!("prismnote {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Ok(CliAction::PrintHelp) => {
            println!("{USAGE}");
            return Ok(());
        }
        Err(message) => {
            eprintln!("prismnote: {message}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    tracing_subscriber::fmt::init();

    // Settle the token-signing secret now rather than on the first login.
    let _ = middleware::auth::get_jwt_secret();

    let notebooks_dir = std::env::var("PRISMNOTE_DIR").unwrap_or_else(|_| {
        format!(
            "{}/.prismnote/notebooks",
            dirs::home_dir().unwrap().display()
        )
    });

    std::fs::create_dir_all(&notebooks_dir)?;

    let prismnote_home = format!("{}/.prismnote", dirs::home_dir().unwrap().display());
    std::fs::create_dir_all(&prismnote_home).ok();
    let ai_config_path = format!("{}/ai_config.json", prismnote_home);

    // AI engine: prefer env vars; otherwise load a previously-saved UI config.
    let ai_engine = if let Ok(provider) = std::env::var("PRISMNOTE_AI_PROVIDER") {
        let config = ai::AIConfig {
            provider,
            ollama_url: std::env::var("PRISMNOTE_OLLAMA_URL").ok(),
            ollama_model: std::env::var("PRISMNOTE_OLLAMA_MODEL").ok(),
            claude_api_key: std::env::var("ANTHROPIC_API_KEY").ok(),
            claude_model: std::env::var("PRISMNOTE_CLAUDE_MODEL").ok(),
            openai_api_key: std::env::var("OPENAI_API_KEY").ok(),
            openai_model: std::env::var("PRISMNOTE_OPENAI_MODEL").ok(),
            tavily_api_key: std::env::var("TAVILY_API_KEY").ok(),
        };
        Some(Arc::new(ai::AIEngine::new(config)))
    } else if let Ok(text) = std::fs::read_to_string(&ai_config_path) {
        match serde_json::from_str::<ai::AIConfig>(&text) {
            Ok(config) => Some(Arc::new(ai::AIEngine::new(config))),
            Err(_) => None,
        }
    } else {
        None
    };

    // Kernels are now spawned lazily, one per notebook (see kernel::KernelRegistry) --
    // just log an early warning here if Python isn't even on PATH, since every
    // real cell execution will otherwise fail later with a less obvious error.
    if std::process::Command::new(kernel::python_binary())
        .arg("--version")
        .output()
        .is_err()
    {
        tracing::warn!("python not found on PATH -- cell execution will fail until it is");
    }
    let kernels = kernel::KernelRegistry::new();

    // Initialize database
    let db_path = format!(
        "{}/.prismnote/prismnote.db",
        dirs::home_dir().unwrap().display()
    );
    let db_pool = db::init::initialize_database(&db_path).await?;

    // Initialize query cache (max 256 MB)
    let query_cache = cache::QueryCache::new(256);

    let state = Arc::new(AppState {
        notebooks_dir,
        ai_engine: tokio::sync::RwLock::new(ai_engine),
        ai_config_path,
        kernels,
        jobs: tokio::sync::Mutex::new(jobs::load_jobs()),
        stream_tx: tokio::sync::broadcast::channel(2048).0,
        db_pool,
        query_cache,
        github: tokio::sync::RwLock::new(github_integration::GitHubManager::new(None)),
        cloud_storage: tokio::sync::RwLock::new(cloud_storage::CloudStorageManager::new()),
    });

    // Background scheduler: every 60s, run any jobs whose schedule is due.
    {
        let sched_state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                api::run_due_jobs(&sched_state).await;
            }
        });
    }

    let auth = axum::middleware::from_fn_with_state(state.clone(), middleware::auth::authenticate);

    let api_routes = Router::new()
        .route(
            "/notebooks",
            get(api::list_notebooks).post(api::create_notebook),
        )
        .route(
            "/notebooks/:id",
            get(api::get_notebook)
                .put(api::update_notebook)
                .delete(api::delete_notebook),
        )
        .route("/notebooks/:id/execute", post(api::execute_cell))
        .route(
            "/notebooks/:id/kernel/interrupt",
            post(api::kernel_interrupt),
        )
        .route("/notebooks/:id/kernel/restart", post(api::kernel_restart))
        .route(
            "/notebooks/:id/kernel/variables",
            get(api::kernel_variables),
        )
        .route("/format", post(api::format_code))
        .route("/explore/overview", post(api::explore_overview))
        .route("/explore/schema", post(api::explore_schema))
        .route("/explore/describe", post(api::explore_describe))
        .route("/explore/lineage", post(api::explore_lineage))
        .route("/explore/page", post(api::explore_page))
        .route("/explore/profile", post(api::explore_profile))
        .route("/explore/aggregate", post(api::explore_aggregate))
        .route("/explore/export-code", post(api::explore_export_code))
        .route("/jobs", get(api::list_jobs).post(api::create_job))
        .route("/jobs/:id", get(api::get_job).delete(api::delete_job))
        .route("/jobs/:id/run", post(api::run_job_now))
        .route("/jobs/run-by-name/:name", post(api::run_job_by_name))
        .route("/jobs/:id/airflow-dag", get(api::job_airflow_dag))
        .route("/git/status", get(api::git_status))
        .route("/git/init", post(api::git_init))
        .route("/git/clone", post(api::git_clone))
        .route("/git/commit", post(api::git_commit))
        .route("/git/push", post(api::git_push))
        .route("/git/pull", post(api::git_pull))
        .route("/deploy/artifacts", get(api::deploy_artifacts))
        .route("/terminal/exec", post(api::terminal_exec))
        .route(
            "/notebooks/:id/suggest-libraries",
            post(api::suggest_libraries),
        )
        .route("/notebooks/:id/libraries/ignore", post(api::ignore_library))
        .route(
            "/notebooks/:id/libraries/ignored",
            get(api::get_ignored_libraries),
        )
        .route(
            "/notebooks/:id/execution-plan",
            post(api::build_execution_plan),
        )
        .route("/ai/explain", post(api::ai_explain))
        .route("/ai/fix", post(api::ai_fix))
        .route("/ai/complete", post(api::ai_complete))
        .route("/ai/edit", post(api::ai_edit))
        .route("/ai/sql", post(api::ai_sql))
        .route("/ai/web-search", post(api::ai_web_search))
        .route("/kernel/python", get(api::python_version))
        .route("/fs/list", get(api::fs_list))
        .route("/fs/read", get(api::fs_read))
        .route("/fs/mkdir", post(api::fs_mkdir))
        .route("/fs/new-file", post(api::fs_new_file))
        .route("/fs/write", post(api::fs_write))
        .route("/fs/rename", post(api::fs_rename))
        .route("/fs/delete", post(api::fs_delete))
        .route("/fs/move", post(api::fs_move))
        .route("/fs/copy", post(api::fs_copy))
        .route("/fs/upload", post(api::fs_upload))
        .route(
            "/ai/config",
            get(api::get_ai_config).post(api::set_ai_config),
        )
        .route("/ai/chat", post(api::ai_chat))
        .route(
            "/databases",
            get(api::list_databases).post(api::create_database),
        )
        .route("/databases/:id/test", post(api::test_database))
        .route("/databases/:id/query", post(api::execute_database_query))
        .route("/databases/:id/query-code", post(api::db_query_code))
        .route(
            "/cloud-warehouses/:id/query-code",
            post(api::warehouse_query_code),
        )
        .route("/databases/:id", delete(api::delete_database))
        .route("/sql/execute", post(api::execute_sql))
        .route("/sql/optimize", post(api::get_query_optimizations))
        .route(
            "/spark/sessions",
            post(api::create_spark_session).get(api::list_spark_sessions),
        )
        .route("/spark/sessions/:id", get(api::get_spark_session))
        .route(
            "/cloud-warehouses",
            post(api::create_cloud_warehouse_connection).get(api::list_cloud_warehouse_connections),
        )
        .route(
            "/cloud-warehouses/:id/test",
            post(api::test_cloud_warehouse_connection),
        )
        .route(
            "/cloud-warehouses/:id/query",
            post(api::execute_cloud_warehouse_query),
        )
        .route(
            "/cloud-warehouses/:id/databases",
            get(api::get_cloud_warehouse_databases),
        )
        .route(
            "/cloud-warehouses/:id/databases/:db/tables",
            get(api::get_cloud_warehouse_tables),
        )
        .route(
            "/cloud-warehouses/:id/estimate-cost",
            post(api::estimate_cloud_query_cost),
        )
        .route(
            "/ai/fine-tuning/jobs",
            post(api::create_fine_tuning_job).get(api::list_fine_tuning_jobs),
        )
        .route("/ai/fine-tuning/jobs/:id", get(api::get_fine_tuning_job))
        .route(
            "/ai/fine-tuning/jobs/:id/start",
            post(integrations::fine_tuning_not_supported),
        )
        .route(
            "/ai/fine-tuning/jobs/:id/cancel",
            post(api::cancel_fine_tuning_job),
        )
        .route(
            "/ai/fine-tuning/jobs/:id/checkpoints",
            get(api::list_model_checkpoints),
        )
        .route(
            "/ai/inference/endpoints",
            post(api::deploy_inference_endpoint).get(api::list_inference_endpoints),
        )
        .route(
            "/ai/inference/endpoints/:id",
            delete(api::delete_inference_endpoint),
        )
        .route(
            "/ai/compute/runpod-instances",
            get(api::get_runpod_instances),
        )
        // Realtime collaboration (v0.4)
        .route(
            "/notebooks/:id/collaborate",
            post(workspace::join_collaboration),
        )
        .route(
            "/notebooks/:id/collaborators",
            get(workspace::get_active_collaborators),
        )
        .route(
            "/notebooks/:id/comments",
            get(workspace::list_comments).post(workspace::post_comment),
        )
        .route(
            "/notebooks/:id/comments/:comment_id",
            delete(workspace::delete_comment),
        )
        .route("/notebooks/:id/lineage", post(workspace::notebook_lineage))
        // File upload/download (v0.4)
        .route(
            "/notebooks/:id/files",
            post(api::upload_file).get(api::list_files),
        )
        .route(
            "/notebooks/:id/files/:file_id",
            get(api::download_file).delete(api::delete_file),
        )
        // Cloud storage (v0.4)
        .route(
            "/cloud-storage",
            post(api::add_cloud_storage).get(api::list_cloud_storage),
        )
        .route("/cloud-storage/:name", delete(api::remove_cloud_storage))
        // GitHub integration (v0.5)
        .route("/github/configure", post(api::configure_github))
        .route("/notebooks/:id/github/sync", post(api::sync_with_github))
        .route("/notebooks/:id/github/push", post(api::push_to_github))
        .route("/notebooks/:id/github/pull", post(api::pull_from_github))
        .route("/notebooks/:id/github/status", get(api::github_status))
        // Typography and display settings
        .route(
            "/settings/display",
            get(workspace::get_display_settings).put(workspace::update_display_settings),
        )
        .route("/settings/fonts/mac", get(api::get_mac_compatible_fonts))
        // Kubernetes and Docker (v1.0)
        .route(
            "/infra/k8s/manifest",
            get(integrations::hosting_not_supported),
        )
        .route(
            "/infra/k8s/deploy",
            post(integrations::hosting_not_supported),
        )
        .route("/infra/k8s/pods", get(integrations::hosting_not_supported))
        .route(
            "/infra/docker/compose",
            get(integrations::hosting_not_supported),
        )
        // dbt integration (v1.0)
        .route(
            "/notebooks/:id/dbt/models",
            get(integrations::list_dbt_models),
        )
        .route("/notebooks/:id/dbt/run", post(integrations::run_dbt_models))
        .route("/notebooks/:id/dbt/test", post(integrations::run_dbt_tests))
        .route("/dbt/config", get(integrations::get_dbt_project_yml))
        // Airflow integration (v1.0)
        .route("/airflow/dags", get(integrations::list_airflow_dags))
        .route(
            "/airflow/dags/:dag_id/trigger",
            post(integrations::trigger_airflow_dag),
        )
        .route(
            "/airflow/dags/:dag_id/status",
            get(integrations::get_airflow_dag_status),
        )
        .route(
            "/airflow/generate-dag",
            post(integrations::generate_airflow_dag),
        )
        // Docker container code execution (v1.0)
        .route("/docker/containers", get(api::list_docker_containers))
        .route(
            "/docker/containers/execute",
            post(api::execute_code_in_container),
        )
        .route(
            "/docker/containers/:container_id/start",
            post(api::start_docker_container),
        )
        .route(
            "/docker/containers/:container_id/stop",
            post(api::stop_docker_container),
        )
        .route(
            "/docker/containers/:container_id",
            delete(api::remove_docker_container),
        )
        .route(
            "/docker/containers/create",
            post(api::create_docker_container),
        )
        .route(
            "/docker/containers/:container_id/logs",
            get(api::get_container_logs),
        )
        .route(
            "/docker/containers/:container_id/stats",
            get(api::get_container_stats),
        )
        .route(
            "/docker/containers/:container_id/files/:path",
            get(api::read_container_file).post(api::write_container_file),
        )
        .route(
            "/docker/containers/:container_id/files-list/:path",
            get(api::get_container_files),
        )
        .route("/docker/images/pull", post(api::pull_docker_image))
        // Sandboxed one-shot code execution: a fresh, resource-limited,
        // network-isolated container per call (see docker_executor::execute_sandboxed).
        .route("/docker/sandbox/execute", post(api::execute_sandboxed_code))
        .route("/docker/sandbox/available", get(api::sandbox_availability))
        // Global search (v0.3)
        .route("/search", post(workspace::search))
        // Authentication endpoints (v1.2.0)
        .route("/auth/status", get(accounts::status))
        .route("/auth/register", post(accounts::register))
        .route("/auth/login", post(accounts::login))
        .route("/auth/google", post(accounts::google))
        .route("/auth/refresh", post(accounts::refresh))
        .route("/auth/me", get(accounts::me))
        .route("/auth/logout", post(accounts::logout))
        .route("/auth/sessions", get(accounts::list_sessions))
        .route(
            "/auth/sessions/:session_id",
            delete(accounts::revoke_session),
        )
        .route("/notebooks/accessible", get(api::list_accessible_notebooks))
        .route("/notebooks/:id/share", post(api::share_notebook))
        .route(
            "/notebooks/:id/access/:user_email",
            delete(api::revoke_notebook_access),
        )
        // RBAC (Role-Based Access Control) endpoints
        .route(
            "/admin/groups",
            post(api::create_group).get(api::list_groups),
        )
        .route(
            "/admin/groups/:group_id/members",
            post(api::add_group_member).get(api::get_group_members),
        )
        .route(
            "/admin/groups/:group_id/members/:user_email",
            delete(api::remove_group_member),
        )
        // Audit Logging endpoints
        .route("/admin/audit/logs", post(api::query_audit_logs))
        .route("/admin/audit/stats", get(api::get_audit_stats))
        .route("/admin/audit/cleanup", post(api::cleanup_audit_logs))
        // Query Result Caching endpoints (v1.2.1)
        .route("/cache/stats", get(api::get_cache_stats))
        .route("/cache/clear", post(api::clear_cache))
        // SQL Autocomplete (v1.2.1)
        .route("/sql/complete", post(api::sql_complete))
        // Execution History (v1.2.1)
        .route(
            "/notebooks/:notebook_id/cells/:cell_id/executions",
            get(api::get_cell_execution_history),
        )
        .route(
            "/notebooks/:notebook_id/execution-stats",
            get(api::get_notebook_execution_stats),
        )
        // Query History & Bookmarks (v1.2.1)
        .route(
            "/queries",
            post(api::save_query).get(api::list_saved_queries),
        )
        .route("/queries/favorites", get(api::get_favorite_queries))
        .route("/queries/search", get(api::search_saved_queries))
        .route("/queries/:query_id", delete(api::delete_saved_query))
        .route(
            "/queries/:query_id/favorite",
            post(api::toggle_query_favorite),
        )
        // Data Preview & Profiling (v1.2.1)
        .route("/data/preview", post(workspace::preview_data))
        .route("/data/column-stats", get(workspace::column_statistics))
        // Data Catalog & Governance (v1.3.0)
        .route("/catalog/register", post(workspace::register_table))
        .route("/catalog/list", get(workspace::list_catalog))
        .route("/catalog/search", get(workspace::search_catalog))
        .route("/catalog/scan", post(workspace::scan_catalog))
        .route(
            "/catalog/:catalog_id",
            delete(workspace::delete_catalog_entry),
        )
        .route("/lineage/add", post(workspace::add_lineage))
        .route("/lineage/:table/:column", get(workspace::get_lineage))
        .route("/governance/set", post(workspace::set_governance))
        .route("/governance/pii-columns", get(workspace::get_pii_columns))
        // PII Detection & Quality Assertions (v1.3.0 Phase 4)
        .route("/pii/detect", post(api::detect_pii))
        .route("/pii/detect-batch", post(api::detect_batch_pii))
        .route(
            "/quality/assertion",
            post(workspace::create_quality_assertion),
        )
        .route(
            "/quality/assertion/:id",
            delete(workspace::delete_quality_assertion),
        )
        .route("/quality/score", get(workspace::get_quality_score))
        .route("/quality/run-checks", get(workspace::run_quality_checks))
        // Rill Data OSS Integration
        .route(
            "/rill/projects",
            post(workspace::create_rill_project).get(workspace::list_rill_projects),
        )
        .route(
            "/rill/projects/:project_id",
            get(workspace::get_rill_project),
        )
        .route(
            "/rill/projects/:project_id/export",
            get(workspace::export_rill_project),
        )
        .route("/rill/dashboards", post(workspace::create_rill_dashboard))
        .route(
            "/rill/dashboards/:project_id/:dashboard_id/embed",
            get(workspace::embed_rill_dashboard),
        )
        .route("/rill/tiles", post(workspace::add_rill_tile))
        // An unknown API path must be an error, not the web page with a 200.
        .fallback(|| async {
            (
                StatusCode::NOT_FOUND,
                axum::Json(serde_json::json!({ "error": "no such API endpoint" })),
            )
        })
        .layer(auth.clone())
        .with_state(state.clone());

    let ws_routes = Router::new()
        .route("/notebook/:id", axum::routing::get(ws::notebook_ws))
        .layer(auth)
        .with_state(state);

    let app = Router::new()
        .nest("/api", api_routes)
        .nest("/ws", ws_routes)
        .fallback(static_handler)
        .layer(DefaultBodyLimit::max(50 * 1024 * 1024))
        .layer(middleware::cors_layer())
        .layer(axum::middleware::from_fn(middleware::origin_guard))
        .layer(TraceLayer::new_for_http());

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    tracing::info!("Server running on http://{}", addr);
    tracing::info!("Serving static files from ./frontend/dist");

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    fn parse(args: &[&str], env: Option<&str>) -> Result<CliAction, String> {
        parse_cli(args.iter().map(|s| s.to_string()), env)
    }

    #[test]
    fn defaults_to_port_8000() {
        assert_eq!(parse(&[], None), Ok(CliAction::Serve { port: 8000 }));
    }

    #[test]
    fn port_flag_forms() {
        assert_eq!(
            parse(&["--port", "9001"], None),
            Ok(CliAction::Serve { port: 9001 })
        );
        assert_eq!(
            parse(&["-p", "9002"], None),
            Ok(CliAction::Serve { port: 9002 })
        );
        assert_eq!(
            parse(&["--port=9003"], None),
            Ok(CliAction::Serve { port: 9003 })
        );
    }

    #[test]
    fn flag_overrides_env_and_env_overrides_default() {
        assert_eq!(
            parse(&[], Some("7000")),
            Ok(CliAction::Serve { port: 7000 })
        );
        assert_eq!(
            parse(&["--port", "7001"], Some("7000")),
            Ok(CliAction::Serve { port: 7001 })
        );
        assert_eq!(parse(&[], Some("")), Ok(CliAction::Serve { port: 8000 }));
    }

    #[test]
    fn version_and_help() {
        assert_eq!(parse(&["--version"], None), Ok(CliAction::PrintVersion));
        assert_eq!(parse(&["-V"], None), Ok(CliAction::PrintVersion));
        assert_eq!(parse(&["--help"], None), Ok(CliAction::PrintHelp));
        assert_eq!(parse(&["-h"], None), Ok(CliAction::PrintHelp));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(&["--port"], None).is_err());
        assert!(parse(&["--port", "0"], None).is_err());
        assert!(parse(&["--port", "70000"], None).is_err());
        assert!(parse(&["--bind", "0.0.0.0"], None).is_err());
        assert!(parse(&["notebook.ipynb"], None).is_err());
        assert!(parse(&[], Some("abc")).is_err());
    }
}
