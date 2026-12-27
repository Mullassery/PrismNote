//! What an account's notebooks have beside their cells: comments, who has them
//! open, display settings, the data catalog with its lineage and quality
//! checks, Rill projects, and the search across all of it.

use crate::api::explore;
use crate::catalog::{CatalogEntry, ColumnMetadata, TableMetadata};
use crate::lineage::{ColumnRef, LineageEdge, LineageGraph};
use crate::middleware::{check_notebook_permission, CurrentUser};
use crate::pii_detector::PiiDetector;
use crate::quality_assertions::{AssertionEngine, AssertionType, QualityAssertion, QualityReport};
use crate::rill_integration::{MeasureConfig, RillDashboard, RillProject, RillTile, TilePosition};
use crate::{records, AppState};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub type Failure = (StatusCode, Json<Value>);
type Reply = Result<Json<Value>, Failure>;
type Params = Query<HashMap<String, String>>;

pub fn fail(status: StatusCode, message: impl ToString) -> Failure {
    (status, Json(json!({ "error": message.to_string() })))
}

fn bad(message: impl ToString) -> Failure {
    fail(StatusCode::BAD_REQUEST, message)
}

fn internal(e: impl std::fmt::Display) -> Failure {
    tracing::error!("Request failed: {e}");
    fail(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong")
}

/// Refuse unless `user` can open (or, with `change`, edit) the notebook. For
/// requests that name it in their body; paths are checked by the middleware.
pub async fn check_access(
    state: &AppState,
    user: &CurrentUser,
    notebook_id: &str,
    change: bool,
) -> Result<(), Failure> {
    if user.is_admin() {
        return Ok(());
    }
    let refused = || {
        fail(
            StatusCode::FORBIDDEN,
            "This notebook is not shared with you",
        )
    };
    if !crate::api::notebook_exists(state, notebook_id) {
        return Err(refused());
    }
    crate::middleware::ownership::claim_for_local(&state.db_pool, notebook_id)
        .await
        .map_err(internal)?;
    match check_notebook_permission(&state.db_pool, &user.user_id, notebook_id).await {
        Ok(p) if p.can_write() || (!change && p.can_read()) => Ok(()),
        _ => Err(refused()),
    }
}

/// Which notebooks' records `user` may see. `None` means all of them.
async fn readable(state: &AppState, user: &CurrentUser) -> Option<HashSet<String>> {
    if user.is_admin() {
        return None;
    }
    let notebooks = crate::api::visible_notebooks(state, user).await;
    Some(notebooks.into_iter().map(|n| n.id).collect())
}

fn allows(readable: &Option<HashSet<String>>, notebook_id: &str) -> bool {
    readable.as_ref().is_none_or(|r| r.contains(notebook_id))
}

// ── Comments ─────────────────────────────────────────────────────────────────

#[derive(Clone, Serialize, Deserialize)]
pub struct Comment {
    comment_id: String,
    notebook_id: String,
    cell_id: Option<String>,
    content: String,
    author_id: String,
    author: String,
    created_at: String,
}

#[derive(Deserialize)]
pub struct NewComment {
    cell_id: Option<String>,
    content: String,
}

pub async fn post_comment(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
    Json(req): Json<NewComment>,
) -> Result<(StatusCode, Json<Comment>), Failure> {
    let content = req.content.trim().to_string();
    if content.is_empty() {
        return Err(bad("The comment is empty"));
    }
    let comment = Comment {
        comment_id: Uuid::new_v4().to_string(),
        notebook_id,
        cell_id: req.cell_id,
        content,
        author_id: user.user_id,
        author: user.email,
        created_at: Utc::now().to_rfc3339(),
    };
    records::put(
        &state.db_pool,
        "comment",
        &comment.comment_id,
        &comment.notebook_id,
        &comment,
    )
    .await
    .map_err(internal)?;
    Ok((StatusCode::CREATED, Json(comment)))
}

pub async fn list_comments(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
) -> Reply {
    let mut comments: Vec<Comment> = records::list(&state.db_pool, "comment")
        .await
        .map_err(internal)?;
    comments.retain(|c| c.notebook_id == notebook_id);
    Ok(Json(json!({ "comments": comments })))
}

pub async fn delete_comment(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path((notebook_id, comment_id)): Path<(String, String)>,
) -> Result<StatusCode, Failure> {
    let found: Option<Comment> = records::get(&state.db_pool, "comment", &comment_id)
        .await
        .map_err(internal)?;
    match found.filter(|c| c.notebook_id == notebook_id) {
        None => Err(fail(StatusCode::NOT_FOUND, "Comment not found")),
        Some(c) if c.author_id != user.user_id && !user.is_admin() => Err(fail(
            StatusCode::FORBIDDEN,
            "Only its author can delete a comment",
        )),
        Some(_) => {
            records::remove(&state.db_pool, "comment", &comment_id)
                .await
                .map_err(internal)?;
            Ok(StatusCode::NO_CONTENT)
        }
    }
}

// ── Who has a notebook open ──────────────────────────────────────────────────

const PRESENT_FOR: Duration = Duration::from_secs(60);

type Presence = HashMap<(String, String), (String, Instant)>;

fn presence() -> &'static Mutex<Presence> {
    static PRESENCE: OnceLock<Mutex<Presence>> = OnceLock::new();
    PRESENCE.get_or_init(Default::default)
}

fn present(notebook_id: &str) -> Vec<Value> {
    let mut all = presence().lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|_, (_, seen)| seen.elapsed() < PRESENT_FOR);
    all.iter()
        .filter(|((notebook, _), _)| notebook == notebook_id)
        .map(|((_, user), (name, _))| json!({ "user_id": user, "name": name }))
        .collect()
}

/// Say that this account has the notebook open. Repeat within a minute to stay
/// on the list. This shares who is here, not edits.
pub async fn join_collaboration(user: CurrentUser, Path(notebook_id): Path<String>) -> Json<Value> {
    presence().lock().unwrap_or_else(|e| e.into_inner()).insert(
        (notebook_id.clone(), user.user_id),
        (user.email, Instant::now()),
    );
    Json(json!({ "collaborators": present(&notebook_id) }))
}

pub async fn get_active_collaborators(Path(notebook_id): Path<String>) -> Json<Value> {
    Json(json!({ "collaborators": present(&notebook_id) }))
}

// ── Display settings ─────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize)]
pub struct DisplaySettings {
    font_size: u32,
    font_family: String,
    line_height: f32,
    theme: String,
}

#[derive(Deserialize)]
pub struct DisplaySettingsUpdate {
    font_size: Option<u32>,
    font_family: Option<String>,
    line_height: Option<f32>,
    theme: Option<String>,
}

async fn display_settings(
    state: &AppState,
    user: &CurrentUser,
) -> Result<DisplaySettings, Failure> {
    let saved = records::get(&state.db_pool, "display", &user.user_id)
        .await
        .map_err(internal)?;
    Ok(saved.unwrap_or_else(|| DisplaySettings {
        font_size: 14,
        font_family: "Roboto Mono".to_string(),
        line_height: 1.6,
        theme: "dark".to_string(),
    }))
}

pub async fn get_display_settings(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<DisplaySettings>, Failure> {
    display_settings(&state, &user).await.map(Json)
}

pub async fn update_display_settings(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<DisplaySettingsUpdate>,
) -> Result<Json<DisplaySettings>, Failure> {
    let mut settings = display_settings(&state, &user).await?;
    if let Some(size) = req.font_size {
        if !(8..=32).contains(&size) {
            return Err(bad("The font size must be from 8 to 32"));
        }
        settings.font_size = size;
    }
    if let Some(height) = req.line_height {
        if !(1.0..=3.0).contains(&height) {
            return Err(bad("The line height must be from 1 to 3"));
        }
        settings.line_height = height;
    }
    if let Some(theme) = req.theme {
        if theme != "light" && theme != "dark" {
            return Err(bad("The theme must be light or dark"));
        }
        settings.theme = theme;
    }
    if let Some(font) = req.font_family {
        if font.trim().is_empty() || font.len() > 100 {
            return Err(bad("Invalid font name"));
        }
        settings.font_family = font;
    }
    records::put(&state.db_pool, "display", &user.user_id, "", &settings)
        .await
        .map_err(internal)?;
    Ok(Json(settings))
}

// ── Data catalog ─────────────────────────────────────────────────────────────

/// How sensitive a catalog table is, and which columns hold personal data.
#[derive(Default, Serialize, Deserialize)]
struct Governance {
    sensitivity: Option<String>,
    #[serde(default)]
    pii: HashMap<String, Vec<String>>,
}

async fn governance(state: &AppState, catalog_id: &str) -> Result<Governance, Failure> {
    let found = records::get(&state.db_pool, "governance", catalog_id).await;
    Ok(found.map_err(internal)?.unwrap_or_default())
}

fn describe(entry: &CatalogEntry, governance: &Governance) -> Value {
    let table = &entry.table_metadata;
    let columns: Vec<Value> = table
        .columns
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "data_type": c.data_type,
                "nullable": c.nullable,
                "description": c.description,
                "pii_category": governance.pii.get(&c.name).map(|p| p.join(", ")),
            })
        })
        .collect();
    json!({
        "catalog_id": entry.catalog_id,
        "notebook_id": entry.notebook_id,
        "table_name": table.name,
        "source_type": table.source_type,
        "row_count": table.row_count,
        "size_bytes": table.size_bytes,
        "columns": columns.len(),
        "column_details": columns,
        "tags": entry.tags,
        "description": entry.description,
        "sensitivity": governance.sensitivity,
        "pii_indicators": !governance.pii.is_empty(),
        "created_at": entry.created_at,
        "updated_at": entry.updated_at,
    })
}

async fn save_entry(state: &AppState, entry: &CatalogEntry) -> Result<(), Failure> {
    records::put(
        &state.db_pool,
        "catalog",
        &entry.catalog_id,
        &entry.notebook_id,
        entry,
    )
    .await
    .map_err(internal)
}

async fn entries(state: &AppState, user: &CurrentUser) -> Result<Vec<CatalogEntry>, Failure> {
    let readable = readable(state, user).await;
    let mut all: Vec<CatalogEntry> = records::list(&state.db_pool, "catalog")
        .await
        .map_err(internal)?;
    all.retain(|e| allows(&readable, &e.notebook_id));
    Ok(all)
}

/// A catalog table by id, if `user` may see it (or, with `change`, edit it).
async fn entry(
    state: &AppState,
    user: &CurrentUser,
    catalog_id: &str,
    change: bool,
) -> Result<CatalogEntry, Failure> {
    let found: Option<CatalogEntry> = records::get(&state.db_pool, "catalog", catalog_id)
        .await
        .map_err(internal)?;
    let entry =
        found.ok_or_else(|| fail(StatusCode::NOT_FOUND, "This table is not in the catalog"))?;
    check_access(state, user, &entry.notebook_id, change).await?;
    Ok(entry)
}

/// Add a table, or refresh the one this notebook already has by that name,
/// which keeps its id, tags and description.
async fn register(
    state: &AppState,
    user: &CurrentUser,
    notebook_id: &str,
    table: TableMetadata,
    tags: Vec<String>,
) -> Result<CatalogEntry, Failure> {
    let all: Vec<CatalogEntry> = records::list(&state.db_pool, "catalog")
        .await
        .map_err(internal)?;
    let known = all
        .into_iter()
        .find(|e| e.notebook_id == notebook_id && e.table_metadata.name == table.name);
    let now = Utc::now();
    let mut entry = known.unwrap_or_else(|| CatalogEntry {
        catalog_id: Uuid::new_v4().to_string(),
        notebook_id: notebook_id.to_string(),
        user_id: user.user_id.clone(),
        table_metadata: table.clone(),
        tags: vec![],
        description: None,
        created_at: now,
        updated_at: now,
    });
    entry.table_metadata = table;
    entry.updated_at = now;
    entry.tags.extend(tags);
    entry.tags.sort();
    entry.tags.dedup();
    save_entry(state, &entry).await?;
    Ok(entry)
}

#[derive(Deserialize)]
pub struct NewColumn {
    name: String,
    data_type: String,
    #[serde(default)]
    nullable: bool,
    description: Option<String>,
}

#[derive(Deserialize)]
pub struct RegisterTableRequest {
    notebook_id: String,
    table_name: String,
    source_type: String,
    row_count: i64,
    columns: Vec<NewColumn>,
    #[serde(default)]
    tags: Vec<String>,
}

fn table_metadata(
    name: String,
    source_type: String,
    row_count: i64,
    size_bytes: i64,
    columns: Vec<ColumnMetadata>,
) -> TableMetadata {
    TableMetadata {
        table_id: Uuid::new_v4().to_string(),
        name,
        source_type,
        row_count,
        columns,
        created_at: Utc::now(),
        last_accessed: Utc::now(),
        size_bytes,
    }
}

fn column(name: &str, data_type: &str, nullable: bool, about: Option<String>) -> ColumnMetadata {
    ColumnMetadata {
        name: name.to_string(),
        data_type: data_type.to_string(),
        nullable,
        description: about,
        // Not kept: they could be personal data.
        sample_values: vec![],
        stats: None,
        created_at: Utc::now(),
    }
}

pub async fn register_table(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<RegisterTableRequest>,
) -> Result<(StatusCode, Json<Value>), Failure> {
    check_access(&state, &user, &req.notebook_id, true).await?;
    let columns: Vec<ColumnMetadata> = req
        .columns
        .into_iter()
        .map(|c| column(&c.name, &c.data_type, c.nullable, c.description))
        .collect();
    let size = crate::api::estimate_table_size_bytes(req.row_count, &columns);
    let table = table_metadata(
        req.table_name,
        req.source_type,
        req.row_count,
        size,
        columns,
    );
    let entry = register(&state, &user, &req.notebook_id, table, req.tags).await?;
    let governance = governance(&state, &entry.catalog_id).await?;
    Ok((StatusCode::CREATED, Json(describe(&entry, &governance))))
}

#[derive(Deserialize)]
pub struct ScanRequest {
    notebook_id: String,
}

/// Put every DataFrame in the notebook's kernel in the catalog, and look for
/// personal data in a sample of each column.
pub async fn scan_catalog(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<ScanRequest>,
) -> Reply {
    check_access(&state, &user, &req.notebook_id, true).await?;
    let found = explore(&state, &req.notebook_id, "tables", json!({})).await?;
    let detector = PiiDetector::new();
    let mut added = vec![];
    for table in found["tables"].as_array().into_iter().flatten() {
        let mut columns = vec![];
        let mut pii = HashMap::new();
        for c in table["columns"].as_array().into_iter().flatten() {
            let text = |key: &str| c[key].as_str().unwrap_or_default().to_string();
            let samples: Vec<String> = c["samples"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect();
            let (name, dtype) = (text("name"), text("dtype"));
            let result = detector.detect_in_column(&name, &dtype, &samples);
            if result.pii_detected {
                let mut kinds: Vec<String> =
                    result.matches.into_iter().map(|m| m.pii_type).collect();
                kinds.sort();
                kinds.dedup();
                pii.insert(name.clone(), kinds);
            }
            columns.push(column(
                &name,
                &dtype,
                c["nulls"].as_i64().unwrap_or(0) > 0,
                None,
            ));
        }
        let metadata = table_metadata(
            table["name"].as_str().unwrap_or_default().to_string(),
            "dataframe".to_string(),
            table["rows"].as_i64().unwrap_or(0),
            table["mem_bytes"].as_i64().unwrap_or(0),
            columns,
        );
        let entry = register(&state, &user, &req.notebook_id, metadata, vec![]).await?;
        let mut rules = governance(&state, &entry.catalog_id).await?;
        rules.pii = pii;
        records::put(
            &state.db_pool,
            "governance",
            &entry.catalog_id,
            &entry.notebook_id,
            &rules,
        )
        .await
        .map_err(internal)?;
        added.push(describe(&entry, &rules));
    }
    Ok(Json(json!({ "entries": added })))
}

pub async fn list_catalog(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Params,
) -> Reply {
    let mut found = entries(&state, &user).await?;
    if let Some(id) = params.get("notebook_id") {
        found.retain(|e| &e.notebook_id == id);
    }
    let pii_only = params.get("pii_only").is_some_and(|v| v == "true");
    describe_all(&state, found, pii_only)
        .await
        .map(|entries| Json(json!({ "entries": entries })))
}

async fn describe_all(
    state: &AppState,
    entries: Vec<CatalogEntry>,
    pii_only: bool,
) -> Result<Vec<Value>, Failure> {
    let mut out = vec![];
    for entry in entries {
        let governance = governance(state, &entry.catalog_id).await?;
        if !pii_only || !governance.pii.is_empty() {
            out.push(describe(&entry, &governance));
        }
    }
    Ok(out)
}

fn entry_matches(entry: &CatalogEntry, query: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(query);
    has(&entry.table_metadata.name)
        || entry.table_metadata.columns.iter().any(|c| has(&c.name))
        || entry.tags.iter().any(|t| has(t))
        || entry.description.as_deref().is_some_and(has)
}

pub async fn search_catalog(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Params,
) -> Reply {
    let query = params
        .get("q")
        .map(|q| q.to_lowercase())
        .unwrap_or_default();
    let mut found = entries(&state, &user).await?;
    found.retain(|e| entry_matches(e, &query));
    let results = describe_all(&state, found, false).await?;
    Ok(Json(json!({ "results": results })))
}

pub async fn delete_catalog_entry(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(catalog_id): Path<String>,
) -> Result<StatusCode, Failure> {
    entry(&state, &user, &catalog_id, true).await?;
    for kind in ["catalog", "governance"] {
        records::remove(&state.db_pool, kind, &catalog_id)
            .await
            .map_err(internal)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct GovernanceRequest {
    catalog_id: String,
    sensitivity: Option<String>,
    description: Option<String>,
    /// The column that `pii_categories` is about.
    column: Option<String>,
    pii_categories: Option<Vec<String>>,
    tags: Option<Vec<String>>,
}

pub async fn set_governance(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<GovernanceRequest>,
) -> Reply {
    let mut entry = entry(&state, &user, &req.catalog_id, true).await?;
    let mut rules = governance(&state, &req.catalog_id).await?;
    if let Some(level) = req.sensitivity {
        if !["public", "internal", "confidential", "restricted"].contains(&level.as_str()) {
            return Err(bad(
                "The sensitivity must be public, internal, confidential or restricted",
            ));
        }
        rules.sensitivity = Some(level);
    }
    if let Some(categories) = req.pii_categories {
        let known = &entry.table_metadata.columns;
        let column = req
            .column
            .filter(|name| known.iter().any(|c| &c.name == name))
            .ok_or_else(|| bad("pii_categories needs the name of one of the table's columns"))?;
        if categories.is_empty() {
            rules.pii.remove(&column);
        } else {
            rules.pii.insert(column, categories);
        }
    }
    if let Some(tags) = req.tags {
        entry.tags = tags;
    }
    if req.description.is_some() {
        entry.description = req.description.filter(|d| !d.trim().is_empty());
    }
    entry.updated_at = Utc::now();
    save_entry(&state, &entry).await?;
    records::put(
        &state.db_pool,
        "governance",
        &entry.catalog_id,
        &entry.notebook_id,
        &rules,
    )
    .await
    .map_err(internal)?;
    Ok(Json(describe(&entry, &rules)))
}

pub async fn get_pii_columns(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Params,
) -> Reply {
    let mut columns = vec![];
    for entry in entries(&state, &user).await? {
        if params
            .get("notebook_id")
            .is_some_and(|id| id != &entry.notebook_id)
        {
            continue;
        }
        for (column, categories) in governance(&state, &entry.catalog_id).await?.pii {
            columns.push(json!({
                "catalog_id": entry.catalog_id,
                "table_name": entry.table_metadata.name,
                "column": column,
                "categories": categories,
            }));
        }
    }
    Ok(Json(
        json!({ "count": columns.len(), "pii_columns": columns }),
    ))
}

// ── Data preview ─────────────────────────────────────────────────────────────

/// What a name typed by a person means: a query, a file, or a DataFrame.
fn data_source(text: &str) -> Value {
    let text = text.trim();
    let start = text.split_whitespace().next().unwrap_or_default();
    if text.contains(char::is_whitespace)
        && ["select", "with", "from"].contains(&start.to_lowercase().as_str())
    {
        json!({ "kind": "sql", "query": text })
    } else if text.contains(['/', '\\', '.']) {
        json!({ "kind": "file", "path": text })
    } else {
        json!({ "kind": "var", "name": text })
    }
}

/// Ask about a data source in its notebook's kernel, or in the shared one for
/// a file or query without a notebook.
async fn ask(
    state: &Arc<AppState>,
    user: &CurrentUser,
    notebook_id: Option<&String>,
    source: &Value,
    op: &str,
    mut request: Value,
) -> Result<Value, Failure> {
    let notebook = match notebook_id {
        Some(id) => {
            check_access(state, user, id, false).await?;
            id.as_str()
        }
        None if source["kind"] == "var" => {
            return Err(bad("A DataFrame needs the notebook_id it is in"))
        }
        None => crate::kernel::KernelRegistry::SYSTEM_KEY,
    };
    request["source"] = source.clone();
    explore(state, notebook, op, request).await
}

#[derive(Deserialize)]
pub struct PreviewRequest {
    /// A DataFrame's name, a file's path or a query.
    data_source: String,
    notebook_id: Option<String>,
    limit: Option<usize>,
}

pub async fn preview_data(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<PreviewRequest>,
) -> Reply {
    let source = data_source(&req.data_source);
    let id = req.notebook_id.as_ref();
    let overview = ask(&state, &user, id, &source, "overview", json!({})).await?;
    let columns = ask(&state, &user, id, &source, "describe", json!({})).await?;
    let limit = json!({ "limit": req.limit.unwrap_or(20) });
    let page = ask(&state, &user, id, &source, "page", limit).await?;
    Ok(Json(json!({
        "data_source": req.data_source,
        "statistics": overview,
        "columns": columns["columns"],
        "preview": { "columns": page["columns"], "rows": page["data"] },
    })))
}

pub async fn column_statistics(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Params,
) -> Reply {
    let need = |name: &str| {
        params
            .get(name)
            .ok_or_else(|| bad(format!("{name} is required")))
    };
    let (column, source) = (need("column")?, data_source(need("data_source")?));
    let id = params.get("notebook_id");
    let request = json!({ "col": column });
    let mut stats = ask(&state, &user, id, &source, "profile", request).await?;
    stats["column"] = json!(column);
    Ok(Json(stats))
}

// ── Lineage ──────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct LineageRequest {
    source_table: String,
    source_column: String,
    target_table: String,
    target_column: String,
    operation: String,
    notebook_id: String,
    #[serde(default)]
    cell_id: String,
}

pub async fn add_lineage(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<LineageRequest>,
) -> Result<(StatusCode, Json<Value>), Failure> {
    check_access(&state, &user, &req.notebook_id, true).await?;
    let id = Uuid::new_v4().to_string();
    let edge = LineageEdge {
        source: ColumnRef {
            table_id: req.source_table,
            column_name: req.source_column,
        },
        target: ColumnRef {
            table_id: req.target_table,
            column_name: req.target_column,
        },
        operation: req.operation,
        cell_id: req.cell_id,
        notebook_id: req.notebook_id,
        created_at: Utc::now(),
    };
    records::put(&state.db_pool, "lineage", &id, &edge.notebook_id, &edge)
        .await
        .map_err(internal)?;
    Ok((StatusCode::CREATED, Json(json!({ "lineage_id": id }))))
}

/// The recorded lineage of a column: see [`add_lineage`].
pub async fn get_lineage(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path((table_id, column_name)): Path<(String, String)>,
) -> Reply {
    let readable = readable(&state, &user).await;
    let edges: Vec<LineageEdge> = records::list(&state.db_pool, "lineage")
        .await
        .map_err(internal)?;
    let mut graph = LineageGraph::new();
    for edge in edges {
        if allows(&readable, &edge.notebook_id) {
            graph.add_edge(edge);
        }
    }
    let found = graph.get_lineage(&ColumnRef {
        table_id,
        column_name,
    });
    Ok(Json(serde_json::to_value(found).map_err(internal)?))
}

#[derive(Deserialize)]
pub struct CodeLineageRequest {
    cells: Vec<Value>,
}

/// Which column came from which, read from the notebook's code and its live
/// DataFrames.
pub async fn notebook_lineage(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<String>,
    Json(req): Json<CodeLineageRequest>,
) -> Reply {
    let request = json!({ "cells": req.cells });
    explore(&state, &notebook_id, "column_lineage", request)
        .await
        .map(Json)
}

// ── Quality checks ───────────────────────────────────────────────────────────

/// A check on one of a notebook's DataFrames.
#[derive(Clone, Serialize, Deserialize)]
struct QualityCheck {
    notebook_id: String,
    table: String,
    assertion: QualityAssertion,
}

#[derive(Deserialize)]
pub struct QualityAssertionRequest {
    /// The DataFrame's name with its notebook, or the id of a catalog table.
    table_id: String,
    notebook_id: Option<String>,
    name: Option<String>,
    assertion_type: String,
    column: Option<String>,
    min: Option<f64>,
    max: Option<f64>,
    pattern: Option<String>,
    max_age_hours: Option<i32>,
    /// For a custom check: a query whose first value is how many rows fail.
    sql_rule: Option<String>,
    severity: Option<String>,
}

/// Turn a `table_id` into a notebook and the name of a DataFrame in it.
async fn quality_table(
    state: &AppState,
    user: &CurrentUser,
    table_id: &str,
    notebook_id: Option<&String>,
    change: bool,
) -> Result<(String, String), Failure> {
    if let Some(notebook) = notebook_id {
        check_access(state, user, notebook, change).await?;
        return Ok((notebook.clone(), table_id.to_string()));
    }
    let entry = entry(state, user, table_id, change).await?;
    Ok((entry.notebook_id, entry.table_metadata.name))
}

fn build_assertion(
    req: &QualityAssertionRequest,
    table: &str,
) -> Result<QualityAssertion, Failure> {
    let column = || {
        req.column
            .as_deref()
            .filter(|c| !c.is_empty())
            .ok_or_else(|| bad("This check needs a column"))
    };
    let mut assertion = match req.assertion_type.as_str() {
        "not_null" => AssertionEngine::create_not_null_assertion(column()?, table),
        "unique" => AssertionEngine::create_unique_assertion(column()?, table),
        "positive" => AssertionEngine::create_positive_assertion(column()?, table),
        "in_range" => {
            let (Some(min), Some(max)) = (req.min, req.max) else {
                return Err(bad("A range check needs min and max"));
            };
            AssertionEngine::create_range_assertion(column()?, table, min, max)
        }
        "pattern" => {
            let pattern = req
                .pattern
                .as_deref()
                .ok_or_else(|| bad("This check needs a pattern"))?;
            AssertionEngine::create_pattern_assertion(column()?, table, pattern)
        }
        "freshness" => {
            let hours = req
                .max_age_hours
                .ok_or_else(|| bad("A freshness check needs max_age_hours"))?;
            AssertionEngine::create_freshness_assertion(column()?, table, hours)
        }
        "custom" => {
            let sql = req
                .sql_rule
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| bad("A custom check needs sql_rule"))?;
            AssertionEngine::create_assertion("Custom check", AssertionType::Custom, sql)
        }
        other => return Err(bad(format!("Unknown kind of check: {other}"))),
    };
    if let Some(name) = req.name.as_ref().filter(|n| !n.trim().is_empty()) {
        assertion.name = name.clone();
    }
    if let Some(severity) = &req.severity {
        if !["warning", "error", "critical"].contains(&severity.as_str()) {
            return Err(bad("The severity must be warning, error or critical"));
        }
        assertion.severity = severity.clone();
    }
    Ok(assertion)
}

pub async fn create_quality_assertion(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<QualityAssertionRequest>,
) -> Result<(StatusCode, Json<Value>), Failure> {
    let (notebook_id, table) =
        quality_table(&state, &user, &req.table_id, req.notebook_id.as_ref(), true).await?;
    let assertion = build_assertion(&req, &table)?;
    let check = QualityCheck {
        notebook_id,
        table,
        assertion,
    };
    records::put(
        &state.db_pool,
        "quality",
        &check.assertion.id,
        &check.notebook_id,
        &check,
    )
    .await
    .map_err(internal)?;
    let body = serde_json::to_value(&check.assertion).map_err(internal)?;
    Ok((StatusCode::CREATED, Json(body)))
}

pub async fn delete_quality_assertion(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, Failure> {
    let found: Option<QualityCheck> = records::get(&state.db_pool, "quality", &id)
        .await
        .map_err(internal)?;
    let check = found.ok_or_else(|| fail(StatusCode::NOT_FOUND, "Check not found"))?;
    check_access(&state, &user, &check.notebook_id, true).await?;
    records::remove(&state.db_pool, "quality", &id)
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Run a query in the notebook's kernel, over its DataFrames, and return the
/// first value.
async fn count(state: &Arc<AppState>, notebook_id: &str, sql: &str) -> Result<i64, Failure> {
    let request = json!({ "source": { "kind": "sql", "query": sql }, "limit": 1 });
    let result = explore(state, notebook_id, "page", request).await?;
    match &result["data"][0][0] {
        Value::Null => Ok(0),
        value => value
            .as_f64()
            .map(|n| n as i64)
            .ok_or_else(|| bad("The query's first value is not a number")),
    }
}

async fn run_checks(
    state: &Arc<AppState>,
    user: &CurrentUser,
    params: &HashMap<String, String>,
) -> Result<QualityReport, Failure> {
    let table_id = params
        .get("table_id")
        .ok_or_else(|| bad("table_id is required"))?;
    let (notebook_id, table) =
        quality_table(state, user, table_id, params.get("notebook_id"), false).await?;
    let mut checks: Vec<QualityCheck> = records::list(&state.db_pool, "quality")
        .await
        .map_err(internal)?;
    checks.retain(|c| c.notebook_id == notebook_id && c.table == table && c.assertion.enabled);

    let total_sql = format!(
        "SELECT COUNT(*) FROM {}",
        crate::quality_assertions::ident(&table)
    );
    let total = if checks.is_empty() {
        0
    } else {
        count(state, &notebook_id, &total_sql).await?
    };
    let mut results = vec![];
    for check in &checks {
        let start = Instant::now();
        let failures = count(state, &notebook_id, &check.assertion.sql_rule).await;
        let mut result = AssertionEngine::parse_assertion_result(
            &check.assertion,
            failures.as_ref().ok().copied(),
            total,
        );
        if let Err((_, Json(body))) = failures {
            result.passed = false;
            result.error_message = body["error"].as_str().map(str::to_string);
        }
        result.duration_ms = start.elapsed().as_millis() as i64;
        results.push(result);
    }
    let failed = |warning: bool| {
        results
            .iter()
            .zip(&checks)
            .filter(|(r, c)| !r.passed && (c.assertion.severity == "warning") == warning)
            .count()
    };
    Ok(QualityReport {
        table_id: table_id.clone(),
        total_assertions: results.len(),
        passed_assertions: results.iter().filter(|r| r.passed).count(),
        failed_assertions: failed(false),
        warning_assertions: failed(true),
        overall_quality_score: QualityReport::calculate_score(&results),
        results,
        generated_at: Utc::now(),
    })
}

/// Run a table's checks now.
pub async fn run_quality_checks(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Params,
) -> Reply {
    let report = run_checks(&state, &user, &params).await?;
    let mut body = serde_json::to_value(&report).map_err(internal)?;
    if report.results.is_empty() {
        // Nothing was checked, so there is no score to give.
        body["overall_quality_score"] = Value::Null;
    }
    Ok(Json(body))
}

pub async fn get_quality_score(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    params: Params,
) -> Reply {
    let mut report = run_quality_checks(user, State(state), params).await?;
    if let Some(map) = report.0.as_object_mut() {
        map.remove("results");
    }
    Ok(report)
}

// ── Rill projects ────────────────────────────────────────────────────────────

async fn rill_project(
    state: &AppState,
    user: &CurrentUser,
    project_id: &str,
    change: bool,
) -> Result<RillProject, Failure> {
    let found: Option<RillProject> = records::get(&state.db_pool, "rill", project_id)
        .await
        .map_err(internal)?;
    let project = found.ok_or_else(|| fail(StatusCode::NOT_FOUND, "Rill project not found"))?;
    check_access(state, user, &project.notebook_id, change).await?;
    Ok(project)
}

async fn save_rill(state: &AppState, project: &mut RillProject) -> Result<(), Failure> {
    project.updated_at = Utc::now();
    records::put(
        &state.db_pool,
        "rill",
        &project.project_id,
        &project.notebook_id,
        project,
    )
    .await
    .map_err(internal)
}

#[derive(Deserialize)]
pub struct CreateRillProjectRequest {
    notebook_id: String,
    name: String,
    description: Option<String>,
}

pub async fn create_rill_project(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateRillProjectRequest>,
) -> Result<(StatusCode, Json<RillProject>), Failure> {
    check_access(&state, &user, &req.notebook_id, true).await?;
    let mut project = RillProject {
        project_id: Uuid::new_v4().to_string(),
        notebook_id: req.notebook_id,
        name: req.name,
        description: req.description,
        rill_repo_url: None,
        dashboards: vec![],
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    save_rill(&state, &mut project).await?;
    Ok((StatusCode::CREATED, Json(project)))
}

pub async fn list_rill_projects(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Query(params): Params,
) -> Reply {
    let readable = readable(&state, &user).await;
    let mut projects: Vec<RillProject> = records::list(&state.db_pool, "rill")
        .await
        .map_err(internal)?;
    projects.retain(|p| {
        allows(&readable, &p.notebook_id)
            && params
                .get("notebook_id")
                .is_none_or(|id| id == &p.notebook_id)
    });
    Ok(Json(
        json!({ "count": projects.len(), "projects": projects }),
    ))
}

pub async fn get_rill_project(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(project_id): Path<String>,
) -> Result<Json<RillProject>, Failure> {
    rill_project(&state, &user, &project_id, false)
        .await
        .map(Json)
}

#[derive(Deserialize)]
pub struct CreateRillDashboardRequest {
    project_id: String,
    name: String,
    title: String,
    source_data: String,
    description: Option<String>,
}

pub async fn create_rill_dashboard(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateRillDashboardRequest>,
) -> Result<(StatusCode, Json<RillDashboard>), Failure> {
    let mut project = rill_project(&state, &user, &req.project_id, true).await?;
    let dashboard = RillDashboard {
        dashboard_id: Uuid::new_v4().to_string(),
        name: req.name,
        title: req.title,
        description: req.description,
        source_data: req.source_data,
        tiles: vec![],
        filters: vec![],
        refresh_interval: None,
        is_public: false,
        created_at: Utc::now(),
    };
    project.dashboards.push(dashboard.clone());
    save_rill(&state, &mut project).await?;
    Ok((StatusCode::CREATED, Json(dashboard)))
}

#[derive(Deserialize)]
pub struct AddRillTileRequest {
    project_id: String,
    dashboard_id: String,
    title: String,
    visualization_type: crate::rill_integration::VisualizationType,
    dimensions: Vec<String>,
    measures: Vec<MeasureConfig>,
}

pub async fn add_rill_tile(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<AddRillTileRequest>,
) -> Result<(StatusCode, Json<RillTile>), Failure> {
    let mut project = rill_project(&state, &user, &req.project_id, true).await?;
    let dashboard = project
        .dashboards
        .iter_mut()
        .find(|d| d.dashboard_id == req.dashboard_id)
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "Dashboard not found"))?;
    let tile = RillTile {
        tile_id: Uuid::new_v4().to_string(),
        title: req.title,
        visualization_type: req.visualization_type,
        dimensions: req.dimensions,
        measures: req.measures,
        filters: vec![],
        // Two to a row, in the order they were added.
        position: TilePosition {
            x: (dashboard.tiles.len() as i32 % 2) * 6,
            y: (dashboard.tiles.len() as i32 / 2) * 4,
            width: 6,
            height: 4,
        },
        refresh_interval: None,
    };
    dashboard.tiles.push(tile.clone());
    save_rill(&state, &mut project).await?;
    Ok((StatusCode::CREATED, Json(tile)))
}

/// The project as the files of a Rill project folder.
pub async fn export_rill_project(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(project_id): Path<String>,
) -> Reply {
    let project = rill_project(&state, &user, &project_id, false).await?;
    Ok(Json(json!({
        "project_id": project.project_id,
        "files": crate::rill_integration::project_files(&project),
        "usage": "Save these files in a folder with your data in its data folder, then run: rill start",
    })))
}

/// Where a dashboard is on a running Rill: `RILL_URL`, or its usual address.
pub async fn embed_rill_dashboard(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path((project_id, dashboard_id)): Path<(String, String)>,
) -> Reply {
    let project = rill_project(&state, &user, &project_id, false).await?;
    let dashboard = project
        .dashboards
        .iter()
        .find(|d| d.dashboard_id == dashboard_id)
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "Dashboard not found"))?;
    let rill = std::env::var("RILL_URL").unwrap_or_else(|_| "http://localhost:9009".to_string());
    let rill = rill.trim_end_matches('/');
    let answered = reqwest::Client::new()
        .get(rill)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .is_ok();
    if !answered {
        return Err(fail(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("Rill is not running at {rill}. Export the project, then run: rill start"),
        ));
    }
    let name = crate::rill_integration::slug(&dashboard.name);
    Ok(Json(json!({ "url": format!("{rill}/explore/{name}") })))
}

// ── Search ───────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct SearchRequest {
    query: String,
    /// Which kinds of thing to look for; all of them if empty.
    #[serde(default)]
    filters: Vec<String>,
    /// The folder open in the file list, to look for files in.
    folder: Option<String>,
}

/// Files under `folder` whose name has `query`. Skips hidden and dependency
/// folders, and gives up after enough entries to stay quick.
fn files_named(folder: &str, query: &str) -> Vec<std::path::PathBuf> {
    let (mut found, mut seen) = (vec![], 0);
    let mut folders = std::collections::VecDeque::new();
    if !folder.is_empty() {
        folders.push_back(std::path::PathBuf::from(folder));
    }
    while let Some(next) = folders.pop_front() {
        for entry in std::fs::read_dir(next).into_iter().flatten().flatten() {
            seen += 1;
            if seen > 20_000 || found.len() >= MOST_RESULTS {
                return found;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.starts_with('.') || name == "node_modules" || name == "__pycache__" {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push_back(entry.path()),
                Ok(kind) if kind.is_file() && name.contains(query) => found.push(entry.path()),
                _ => {}
            }
        }
    }
    found
}

/// Most results of one kind.
const MOST_RESULTS: usize = 25;

struct Search<'a> {
    query: String,
    filters: &'a [String],
    results: Vec<Value>,
}

impl Search<'_> {
    fn wants(&self, category: &str) -> bool {
        self.filters.is_empty() || self.filters.iter().any(|f| f == category)
    }

    /// Keep an item if its title or text has the query. `target` says where
    /// the item is, for opening it.
    fn offer(&mut self, category: &str, title: &str, text: &str, target: Value) {
        let in_title = title.to_lowercase().contains(&self.query);
        let line = text
            .lines()
            .find(|l| l.to_lowercase().contains(&self.query));
        if !in_title && line.is_none() {
            return;
        }
        let same = self.results.iter().filter(|r| r["category"] == category);
        if same.count() >= MOST_RESULTS {
            return;
        }
        let exact = title.to_lowercase() == self.query;
        let line = line.or_else(|| text.lines().find(|l| !l.trim().is_empty()));
        let shown: String = line.unwrap_or_default().trim().chars().take(200).collect();
        self.results.push(json!({
            "id": format!("{category}-{}", self.results.len()),
            "title": title,
            "category": category,
            "content": shown,
            "score": if exact { 1.0 } else if in_title { 0.8 } else { 0.5 },
            "target": target,
        }));
    }
}

pub async fn search(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Json(req): Json<SearchRequest>,
) -> Reply {
    let start = Instant::now();
    let query = req.query.trim().to_lowercase();
    if query.is_empty() {
        return Ok(Json(json!({ "results": [], "total": 0 })));
    }
    let mut search = Search {
        query,
        filters: &req.filters,
        results: vec![],
    };
    let notebooks = crate::api::visible_notebooks(&state, &user).await;
    let names: HashMap<&str, &str> = notebooks
        .iter()
        .map(|n| (n.id.as_str(), n.name.as_str()))
        .collect();

    if search.wants("notebook") {
        for notebook in &notebooks {
            search.offer(
                "notebook",
                &notebook.name,
                "",
                json!({ "notebook_id": notebook.id }),
            );
            for (index, cell) in notebook.cells.iter().enumerate() {
                search.offer(
                    "notebook",
                    &format!("Cell {} in {}", index + 1, notebook.name),
                    &cell.source.join(""),
                    json!({ "notebook_id": notebook.id, "cell_id": cell.id }),
                );
            }
        }
    }
    if search.wants("table") {
        for entry in entries(&state, &user).await? {
            let columns: Vec<&str> = entry
                .table_metadata
                .columns
                .iter()
                .map(|c| c.name.as_str())
                .collect();
            search.offer(
                "table",
                &entry.table_metadata.name,
                &columns.join(", "),
                json!({ "catalog_id": entry.catalog_id, "notebook_id": entry.notebook_id }),
            );
        }
    }
    if search.wants("variable") {
        for notebook in &notebooks {
            // Only kernels that are running, and not while they run a cell.
            let Some(handle) = state.kernels.get(&notebook.id).await else {
                continue;
            };
            let Ok(mut kernel) = handle.manager.try_lock() else {
                continue;
            };
            let Ok(variables) = kernel.inspect().await else {
                continue;
            };
            for v in variables.as_array().into_iter().flatten() {
                search.offer(
                    "variable",
                    v["name"].as_str().unwrap_or_default(),
                    v["preview"].as_str().unwrap_or_default(),
                    json!({ "notebook_id": notebook.id, "context": notebook.name }),
                );
            }
        }
    }
    if search.wants("comment") {
        let comments: Vec<Comment> = records::list(&state.db_pool, "comment")
            .await
            .map_err(internal)?;
        for c in comments {
            if let Some(name) = names.get(c.notebook_id.as_str()) {
                search.offer(
                    "comment",
                    &format!("{} in {name}", c.author),
                    &c.content,
                    json!({ "notebook_id": c.notebook_id, "cell_id": c.cell_id }),
                );
            }
        }
    }
    if search.wants("history") {
        let runs: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT notebook_id, cell_id, start_time, code_preview FROM execution_history
             WHERE code_preview IS NOT NULL AND instr(lower(code_preview), ?) > 0
             ORDER BY start_time DESC LIMIT 500",
        )
        .bind(&search.query)
        .fetch_all(&state.db_pool)
        .await
        .map_err(internal)?;
        let mut seen = HashSet::new();
        for (notebook_id, cell_id, at, code) in runs {
            let Some(name) = names.get(notebook_id.as_str()) else {
                continue;
            };
            if seen.insert((cell_id.clone(), code.clone())) {
                search.offer(
                    "history",
                    &format!("Ran in {name}, {}", at.get(..16).unwrap_or(&at)),
                    &code,
                    json!({ "notebook_id": notebook_id, "cell_id": cell_id }),
                );
            }
        }
    }
    if search.wants("connection") {
        for (id, name, kind) in crate::api::saved_connections() {
            search.offer("connection", &name, &kind, json!({ "connection_id": id }));
        }
    }
    if search.wants("file") {
        let folder = req.folder.clone().unwrap_or_default();
        let wanted = search.query.clone();
        let files = tokio::task::spawn_blocking(move || files_named(&folder, &wanted))
            .await
            .map_err(internal)?;
        for file in files {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            search.offer(
                "file",
                &name,
                &file.to_string_lossy(),
                json!({ "path": file }),
            );
        }
    }

    let mut results = search.results;
    results.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .partial_cmp(&a["score"].as_f64())
            .unwrap()
    });
    Ok(Json(json!({
        "total": results.len(),
        "results": results,
        "execution_time_ms": start.elapsed().as_millis() as u64,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ranks_titles_above_text_and_shows_the_matching_line() {
        let mut search = Search {
            query: "sales".into(),
            filters: &["notebook".to_string()],
            results: vec![],
        };
        assert!(search.wants("notebook") && !search.wants("table"));
        search.offer(
            "notebook",
            "Cell 1",
            "import os\ntotal_sales = 3",
            json!({}),
        );
        search.offer("notebook", "Sales report", "", json!({}));
        search.offer("notebook", "Other", "nothing here", json!({}));
        assert_eq!(search.results.len(), 2);
        assert_eq!(search.results[0]["content"], "total_sales = 3");
        assert!(search.results[1]["score"].as_f64() > search.results[0]["score"].as_f64());
    }

    #[test]
    fn files_are_found_by_name_outside_hidden_folders() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["data", ".git"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
            std::fs::write(dir.path().join(folder).join("Sales.csv"), "").unwrap();
        }
        let found = files_named(dir.path().to_str().unwrap(), "sales");
        assert_eq!(found, [dir.path().join("data/Sales.csv")]);
        assert!(files_named("", "sales").is_empty());
    }

    #[test]
    fn a_data_source_is_a_query_a_file_or_a_dataframe() {
        assert_eq!(data_source("SELECT * FROM a.b")["kind"], "sql");
        assert_eq!(data_source("/tmp/my data.csv")["kind"], "file");
        assert_eq!(data_source("sales.parquet")["kind"], "file");
        assert_eq!(data_source("sales")["kind"], "var");
    }

    fn request(kind: &str) -> QualityAssertionRequest {
        serde_json::from_value(json!({ "table_id": "t", "assertion_type": kind })).unwrap()
    }

    #[test]
    fn a_check_without_what_it_needs_is_refused() {
        for kind in ["not_null", "in_range", "pattern", "custom", "nonsense"] {
            assert!(build_assertion(&request(kind), "t").is_err(), "{kind}");
        }
        let mut good = request("not_null");
        good.column = Some("a".into());
        good.severity = Some("warning".into());
        assert_eq!(build_assertion(&good, "t").unwrap().severity, "warning");
        good.severity = Some("mild".into());
        assert!(build_assertion(&good, "t").is_err());
    }
}
