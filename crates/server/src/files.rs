use crate::models::{Cell, Notebook, NotebookMetadata, Output};
use anyhow::{anyhow, Result};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Prefix of the id given to a notebook opened from the server file browser:
/// `local-` followed by the file's absolute path.
const LOCAL_PREFIX: &str = "local-";

/// The `.ipynb` file a notebook id refers to.
///
/// `local-<absolute path>.ipynb` is that very file, so saving a notebook
/// opened from the Files panel writes back to it. Any other id is a file name
/// inside the notebooks folder, and may not contain path separators.
pub fn notebook_path(notebooks_dir: &str, id: &str) -> Option<PathBuf> {
    if let Some(path) = id.strip_prefix(LOCAL_PREFIX).map(Path::new) {
        if path.is_absolute() {
            return path
                .extension()
                .is_some_and(|ext| ext == "ipynb")
                .then(|| path.to_path_buf());
        }
    }
    if id.is_empty() || id.contains(['/', '\\', '\0']) {
        return None;
    }
    Some(Path::new(notebooks_dir).join(format!("{id}.ipynb")))
}

/// Read and convert the notebook stored at `path`, known to clients as `id`.
pub fn read_notebook(path: &Path, id: &str) -> Result<Notebook> {
    from_ipynb(serde_json::from_str(&std::fs::read_to_string(path)?)?, id)
}

/// Every readable notebook in the notebooks folder, sorted by name.
pub fn list_notebooks(notebooks_dir: &str) -> Vec<(PathBuf, Notebook)> {
    let mut found: Vec<_> = std::fs::read_dir(notebooks_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "ipynb"))
        .filter_map(|path| {
            let id = path.file_stem()?.to_str()?.to_string();
            let notebook = read_notebook(&path, &id).ok()?;
            Some((path, notebook))
        })
        .collect();
    found.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    found
}

/// nbformat "multiline strings" are either a list of lines or one string.
fn multiline(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(s) => Some(s.split_inclusive('\n').map(String::from).collect()),
        Value::Array(lines) => Some(
            lines
                .iter()
                .filter_map(|line| line.as_str().map(String::from))
                .collect(),
        ),
        _ => None,
    }
}

fn string(value: &Value) -> Option<String> {
    value.as_str().map(String::from)
}

/// Used when a notebook file carries no PrismNote name: its file name, unless
/// that is just the random id PrismNote stores its own notebooks under.
fn name_from_id(id: &str) -> String {
    let stem = Path::new(id.strip_prefix(LOCAL_PREFIX).unwrap_or(id))
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(id);
    let stem = stem.strip_suffix(".ipynb").unwrap_or(stem);
    if stem.is_empty() || uuid::Uuid::parse_str(stem).is_ok() {
        "Untitled".to_string()
    } else {
        stem.to_string()
    }
}

fn output_from_ipynb(out: &Value) -> Output {
    let traceback = multiline(&out["traceback"]);
    Output {
        output_type: string(&out["output_type"]).unwrap_or_else(|| "stream".to_string()),
        data: out["data"].is_object().then(|| out["data"].clone()),
        text: multiline(&out["text"]),
        metadata: out["metadata"].is_object().then(|| out["metadata"].clone()),
        name: string(&out["name"]),
        ename: string(&out["ename"]),
        evalue: string(&out["evalue"]),
        traceback,
    }
}

/// Converts a Jupyter .ipynb notebook to our internal Notebook format.
/// `id` is the id clients use for this file (see [`notebook_path`]).
pub fn from_ipynb(ipynb: Value, id: &str) -> Result<Notebook> {
    if !ipynb.is_object() {
        return Err(anyhow!("not a notebook: expected a JSON object"));
    }

    let mut seen = HashSet::new();
    let cells = ipynb["cells"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|cell| {
            let id = string(&cell["id"])
                .filter(|id| !id.is_empty() && seen.insert(id.clone()))
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let mut metadata = cell["metadata"].as_object().cloned().unwrap_or_default();
            let ours = metadata.remove("prismnote").unwrap_or_default();
            Cell {
                id,
                cell_type: string(&cell["cell_type"]).unwrap_or_else(|| "code".to_string()),
                source: multiline(&cell["source"]).unwrap_or_default(),
                outputs: cell["outputs"]
                    .as_array()
                    .map(|outputs| outputs.iter().map(output_from_ipynb).collect())
                    .unwrap_or_default(),
                execution_count: cell["execution_count"].as_u64().map(|n| n as usize),
                metadata: Value::Object(metadata),
                language: string(&ours["language"]),
                sql_connection: string(&ours["sql_connection"]),
            }
        })
        .collect();

    let mut metadata = ipynb["metadata"].as_object().cloned().unwrap_or_default();
    let ours = metadata.remove("prismnote").unwrap_or_default();
    Ok(Notebook {
        id: id.to_string(),
        name: string(&ours["name"]).unwrap_or_else(|| name_from_id(id)),
        cells,
        metadata: Value::Object(metadata),
        prismnote_metadata: serde_json::from_value::<NotebookMetadata>(ours).ok(),
    })
}

/// A cell id nbformat 4.5 accepts: 1-64 of `[a-zA-Z0-9-_]`, unique per file.
fn valid_cell_id(id: &str, seen: &mut HashSet<String>) -> String {
    let id: String = id
        .chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !id.is_empty() && seen.insert(id.clone()) {
        return id;
    }
    let id = uuid::Uuid::new_v4().to_string();
    seen.insert(id.clone());
    id
}

/// Each output type has its own required fields in nbformat.
fn output_to_ipynb(out: &Output, execution_count: Option<usize>) -> Value {
    let data = out.data.clone().unwrap_or_else(|| json!({}));
    let metadata = out.metadata.clone().unwrap_or_else(|| json!({}));
    match out.output_type.as_str() {
        "error" => json!({
            "output_type": "error",
            "ename": out.ename.as_deref().unwrap_or("Error"),
            "evalue": out.evalue.as_deref().unwrap_or(""),
            "traceback": out.traceback.as_ref().or(out.text.as_ref()).cloned().unwrap_or_default(),
        }),
        "execute_result" => json!({
            "output_type": "execute_result",
            "data": data,
            "metadata": metadata,
            "execution_count": execution_count,
        }),
        "stream" => json!({
            "output_type": "stream",
            "name": out.name.as_deref().unwrap_or("stdout"),
            "text": out.text.clone().unwrap_or_default(),
        }),
        other => json!({ "output_type": other, "data": data, "metadata": metadata }),
    }
}

/// Converts our internal Notebook to .ipynb format
pub fn to_ipynb(notebook: &Notebook) -> Value {
    let mut seen = HashSet::new();
    let cells: Vec<Value> = notebook
        .cells
        .iter()
        .map(|cell| {
            let mut metadata = cell.metadata.as_object().cloned().unwrap_or_default();
            let mut ours = Map::new();
            if let Some(language) = &cell.language {
                ours.insert("language".to_string(), json!(language));
            }
            if let Some(connection) = &cell.sql_connection {
                ours.insert("sql_connection".to_string(), json!(connection));
            }
            if !ours.is_empty() {
                metadata.insert("prismnote".to_string(), Value::Object(ours));
            }
            let mut out = json!({
                "id": valid_cell_id(&cell.id, &mut seen),
                "cell_type": cell.cell_type,
                "metadata": metadata,
                "source": cell.source,
            });
            // Only code cells have these; nbformat rejects them elsewhere.
            if cell.cell_type == "code" {
                out["execution_count"] = json!(cell.execution_count);
                out["outputs"] = cell
                    .outputs
                    .iter()
                    .map(|o| output_to_ipynb(o, cell.execution_count))
                    .collect();
            }
            out
        })
        .collect();

    let mut metadata = notebook.metadata.as_object().cloned().unwrap_or_default();
    let mut ours = serde_json::to_value(&notebook.prismnote_metadata)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    ours.insert("name".to_string(), json!(notebook.name));
    metadata.insert("prismnote".to_string(), Value::Object(ours));

    json!({
        "cells": cells,
        "metadata": metadata,
        "nbformat": 4,
        "nbformat_minor": 5,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(cells: Value) -> Notebook {
        from_ipynb(json!({ "cells": cells, "metadata": {} }), "report").unwrap()
    }

    #[test]
    fn name_ids_and_cell_settings_survive_a_save_and_reload() {
        let mut nb = load(json!([
            { "id": "c1", "cell_type": "code", "source": ["select 1"], "metadata": {} }
        ]));
        nb.name = "My Analysis".into();
        nb.cells[0].language = Some("sql".into());
        nb.cells[0].sql_connection = Some("conn-1".into());

        let again = from_ipynb(to_ipynb(&nb), &nb.id).unwrap();
        assert_eq!(again.id, "report");
        assert_eq!(again.name, "My Analysis");
        assert_eq!(again.cells[0].id, "c1");
        assert_eq!(again.cells[0].language.as_deref(), Some("sql"));
        assert_eq!(again.cells[0].sql_connection.as_deref(), Some("conn-1"));
        assert!(again.metadata.get("prismnote").is_none());
    }

    #[test]
    fn unnamed_files_are_named_after_the_file() {
        for (id, name) in [
            ("report", "report"),
            ("local-/home/me/My data.ipynb", "My data"),
            ("5d9fb780-2b87-401f-ae88-113e9e12b60f", "Untitled"),
        ] {
            assert_eq!(from_ipynb(json!({}), id).unwrap().name, name);
        }
    }

    #[test]
    fn single_string_source_and_text_are_kept() {
        let nb = load(json!([{
            "cell_type": "code", "metadata": {}, "source": "a = 1\nprint(a)",
            "outputs": [{ "output_type": "stream", "name": "stderr", "text": "one\ntwo" }]
        }]));
        assert_eq!(nb.cells[0].source, ["a = 1\n", "print(a)"]);
        let out = &to_ipynb(&nb)["cells"][0]["outputs"][0];
        assert_eq!(out["name"], "stderr");
        assert_eq!(out["text"], json!(["one\n", "two"]));
    }

    #[test]
    fn error_details_are_kept() {
        let error = json!({
            "output_type": "error", "ename": "ValueError", "evalue": "bad", "traceback": ["t1", "t2"]
        });
        let nb = load(json!([
            { "cell_type": "code", "metadata": {}, "source": [], "outputs": [error] }
        ]));
        assert_eq!(to_ipynb(&nb)["cells"][0]["outputs"][0], error);
    }

    #[test]
    fn written_cells_are_valid_nbformat() {
        let mut nb = load(json!([
            { "id": "0.abc", "cell_type": "code", "metadata": {}, "source": [] },
            { "id": "0.abc", "cell_type": "markdown", "metadata": {}, "source": ["# hi"] }
        ]));
        nb.cells[1].id = "0.abc".into();
        let ipynb = to_ipynb(&nb);
        assert_eq!(ipynb["cells"][0]["id"], "0_abc");
        assert_ne!(ipynb["cells"][1]["id"], "0_abc");
        assert!(ipynb["cells"][1].get("outputs").is_none());
        assert!(ipynb["cells"][1].get("execution_count").is_none());
    }

    #[test]
    fn ids_resolve_only_to_notebook_files() {
        let path = |id| notebook_path("/nbs", id);
        assert_eq!(path("abc"), Some("/nbs/abc.ipynb".into()));
        #[cfg(unix)]
        assert_eq!(
            path("local-/home/me/a.ipynb"),
            Some("/home/me/a.ipynb".into())
        );
        for bad in ["", "../x", "a/b", "a\\b", "local-/etc/passwd", "local-../x"] {
            assert_eq!(path(bad), None, "{bad}");
        }
    }
}
