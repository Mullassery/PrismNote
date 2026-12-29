use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NotebookMetadata {
    #[serde(default)]
    pub ignored_libraries: Vec<IgnoredLibraryRecord>,
    #[serde(default = "enabled")]
    pub library_suggestions_enabled: bool,
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IgnoredLibraryRecord {
    pub name: String,
    pub reason: Option<String>,
    pub ignored_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notebook {
    pub id: String,
    pub name: String,
    pub cells: Vec<Cell>,
    pub metadata: serde_json::Value,
    #[serde(default)]
    pub prismnote_metadata: Option<NotebookMetadata>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cell {
    pub id: String,
    pub cell_type: String, // "code" or "markdown"
    #[serde(deserialize_with = "lines")]
    pub source: Vec<String>,
    pub outputs: Vec<Output>,
    pub execution_count: Option<usize>,
    pub metadata: serde_json::Value,
    /// Language picked for this cell in the UI (absent means Python).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Database connection picked for a SQL cell.
    #[serde(
        default,
        rename = "sqlConnection",
        skip_serializing_if = "Option::is_none"
    )]
    pub sql_connection: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Output {
    pub output_type: String,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "optional_lines")]
    pub text: Option<Vec<String>>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
    /// Stream outputs: "stdout" or "stderr".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    // Error outputs:
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evalue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceback: Option<Vec<String>>,
}

/// Text as nbformat allows it: one string, or a list of lines.
#[derive(Deserialize)]
#[serde(untagged)]
enum Lines {
    One(String),
    Many(Vec<String>),
}

impl From<Lines> for Vec<String> {
    fn from(lines: Lines) -> Self {
        match lines {
            Lines::One(s) => s.split_inclusive('\n').map(String::from).collect(),
            Lines::Many(v) => v,
        }
    }
}

fn lines<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Lines::deserialize(d).map(Into::into)
}

fn optional_lines<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    Option::<Lines>::deserialize(d).map(|lines| lines.map(Into::into))
}

#[derive(Deserialize)]
pub struct ExecuteCellRequest {
    #[serde(default)]
    pub cell_id: String,
    /// Code to execute. When provided, the server runs this directly and does
    /// not depend on the notebook file on disk or cell-id lookup.
    #[serde(default)]
    pub code: Option<String>,
    /// Language picked for the cell. Python if absent.
    #[serde(default)]
    pub language: Option<String>,
    /// Saved database a SQL cell queries. The notebook's DataFrames if absent.
    #[serde(default)]
    pub sql_connection: Option<String>,
}

#[derive(Serialize)]
pub struct ExecuteCellResponse {
    pub execution_count: usize,
    pub outputs: Vec<Output>,
}
