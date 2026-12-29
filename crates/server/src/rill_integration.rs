use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// Rill Data project configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RillProject {
    pub project_id: String,
    pub notebook_id: String,
    pub name: String,
    pub description: Option<String>,
    pub rill_repo_url: Option<String>, // Git URL for Rill Data project
    pub dashboards: Vec<RillDashboard>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RillDashboard {
    pub dashboard_id: String,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub source_data: String, // Table or query name in notebook
    pub tiles: Vec<RillTile>,
    pub filters: Vec<RillFilter>,
    pub refresh_interval: Option<i32>, // seconds
    pub is_public: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RillTile {
    pub tile_id: String,
    pub title: String,
    pub visualization_type: VisualizationType,
    pub dimensions: Vec<String>,      // Column names for grouping
    pub measures: Vec<MeasureConfig>, // Aggregations
    pub filters: Vec<String>,
    pub position: TilePosition,
    pub refresh_interval: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualizationType {
    Table,
    BarChart,
    LineChart,
    ScatterPlot,
    PieChart,
    AreaChart,
    Heatmap,
    GeoMap,
    MetricCard,
    Gauge,
    Funnel,
    Sankey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeasureConfig {
    pub name: String,
    pub column: String,
    pub aggregation: AggregationType, // SUM, AVG, COUNT, MIN, MAX, etc.
    pub format: Option<String>,       // Number format
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AggregationType {
    Sum,
    Avg,
    Count,
    Min,
    Max,
    Stddev,
    Variance,
    Distinct,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TilePosition {
    pub x: i32,
    pub y: i32,
    pub width: i32,  // Grid units
    pub height: i32, // Grid units
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RillFilter {
    pub filter_id: String,
    pub column: String,
    pub filter_type: FilterType,
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterType {
    Dropdown,
    Range,
    Date,
    Search,
    Checkbox,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RillDataSource {
    pub source_id: String,
    pub name: String,
    pub source_type: DataSourceType,
    pub duckdb_query: String,           // SQL query for DuckDB
    pub notebook_table: Option<String>, // Reference to notebook variable/table
    pub refresh_interval: Option<i32>,
    pub is_cached: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSourceType {
    DuckdbQuery,
    NotebookVariable,
    ParquetFile,
    CsvFile,
}

/// Rill configuration for PrismNote
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RillConfig {
    pub enabled: bool,
    pub rill_local_path: Option<String>, // Path to local Rill Data installation
    pub rill_server_url: Option<String>, // URL if using hosted Rill
    pub auto_generate_dashboards: bool,  // Auto-create dashboards from notebooks
    pub default_refresh_interval: i32,   // seconds
}

/// A name Rill accepts for a file, table or column alias.
pub fn slug(name: &str) -> String {
    let kept: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let kept = kept.trim_matches('_');
    if kept.is_empty() {
        "untitled".to_string()
    } else {
        kept.to_string()
    }
}

/// Quoted for YAML: a JSON string is a valid YAML one.
fn quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

fn expression(measure: &MeasureConfig) -> String {
    let column = format!("\"{}\"", measure.column.replace('"', "\"\""));
    match measure.aggregation {
        AggregationType::Count if measure.column.is_empty() => "COUNT(*)".to_string(),
        AggregationType::Count => format!("COUNT({column})"),
        AggregationType::Distinct => format!("COUNT(DISTINCT {column})"),
        AggregationType::Sum => format!("SUM({column})"),
        AggregationType::Avg => format!("AVG({column})"),
        AggregationType::Min => format!("MIN({column})"),
        AggregationType::Max => format!("MAX({column})"),
        AggregationType::Stddev => format!("STDDEV({column})"),
        AggregationType::Variance => format!("VARIANCE({column})"),
    }
}

/// The files of a Rill project: for each dashboard a model over its data, the
/// measures and dimensions its tiles use, and an explore page.
pub fn project_files(project: &RillProject) -> std::collections::BTreeMap<String, String> {
    let mut files = std::collections::BTreeMap::new();
    files.insert(
        "rill.yaml".to_string(),
        format!(
            "compiler: rillv1\ndisplay_name: {}\n",
            quoted(&project.name)
        ),
    );
    for dashboard in &project.dashboards {
        let name = slug(&dashboard.name);
        // A path is read as it is; a DataFrame has to be saved to a file first.
        let source = &dashboard.source_data;
        let path = if source.contains(['/', '.']) {
            source.clone()
        } else {
            format!("data/{source}.parquet")
        };
        files.insert(
            format!("models/{name}.sql"),
            format!(
                "-- From a DataFrame: {}.to_parquet(\"data/{}.parquet\")\nSELECT * FROM '{}'\n",
                slug(source),
                slug(source),
                path.replace('\'', "''")
            ),
        );

        let mut dimensions: Vec<&String> = vec![];
        let mut measures: Vec<(String, &MeasureConfig)> = vec![];
        for tile in &dashboard.tiles {
            for dimension in &tile.dimensions {
                if !dimensions.contains(&dimension) {
                    dimensions.push(dimension);
                }
            }
            for measure in &tile.measures {
                let id = slug(&measure.name);
                if !measures.iter().any(|(known, _)| *known == id) {
                    measures.push((id, measure));
                }
            }
        }
        let mut view = format!(
            "version: 1\ntype: metrics_view\ndisplay_name: {}\nmodel: {name}\n",
            quoted(&dashboard.title)
        );
        if !dimensions.is_empty() {
            view.push_str("dimensions:\n");
        }
        for column in dimensions {
            view.push_str(&format!(
                "  - name: {}\n    display_name: {}\n    column: {}\n",
                slug(column),
                quoted(column),
                quoted(column)
            ));
        }
        // Rill needs at least one measure.
        view.push_str("measures:\n");
        if measures.is_empty() {
            view.push_str("  - name: total_rows\n    expression: COUNT(*)\n");
        }
        for (id, measure) in measures {
            view.push_str(&format!(
                "  - name: {id}\n    display_name: {}\n    expression: {}\n",
                quoted(&measure.name),
                quoted(&expression(measure))
            ));
        }
        files.insert(format!("metrics/{name}_metrics.yaml"), view);
        files.insert(
            format!("dashboards/{name}.yaml"),
            format!(
                "type: explore\ndisplay_name: {}\nmetrics_view: {name}_metrics\ndimensions: '*'\nmeasures: '*'\n",
                quoted(&dashboard.title)
            ),
        );
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_export_has_every_file_and_quotes_what_users_typed() {
        let project: RillProject = serde_json::from_value(serde_json::json!({
            "project_id": "p", "notebook_id": "n", "name": "My: project",
            "created_at": Utc::now(), "updated_at": Utc::now(),
            "dashboards": [{
                "dashboard_id": "d", "name": "Sales by region", "title": "Say \"hi\"",
                "source_data": "sales", "filters": [], "is_public": false, "created_at": Utc::now(),
                "tiles": [{
                    "tile_id": "t", "title": "x", "visualization_type": "bar_chart",
                    "dimensions": ["region"], "filters": [],
                    "measures": [{"name": "Total", "column": "amount", "aggregation": "SUM"}],
                    "position": {"x": 0, "y": 0, "width": 6, "height": 4}
                }]
            }]
        }))
        .unwrap();
        let files = project_files(&project);
        assert_eq!(
            files.keys().collect::<Vec<_>>(),
            [
                "dashboards/sales_by_region.yaml",
                "metrics/sales_by_region_metrics.yaml",
                "models/sales_by_region.sql",
                "rill.yaml"
            ]
        );
        assert!(files["rill.yaml"].contains(r#""My: project""#));
        assert!(files["models/sales_by_region.sql"].contains("FROM 'data/sales.parquet'"));
        let metrics = &files["metrics/sales_by_region_metrics.yaml"];
        assert!(metrics.contains(r#"expression: "SUM(\"amount\")""#));
        assert!(metrics.contains(r#"display_name: "Say \"hi\"""#));
    }
}
