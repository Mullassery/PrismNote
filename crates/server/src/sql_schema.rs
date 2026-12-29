use serde::{Deserialize, Serialize};

/// SQL schema information for autocomplete
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaInfo {
    pub tables: Vec<TableSchema>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableSchema {
    pub name: String,
    pub columns: Vec<ColumnSchema>,
    pub row_count: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColumnSchema {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
}

/// Autocomplete suggestion
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletionSuggestion {
    pub label: String,
    pub kind: String, // "keyword" | "table" | "column" | "function"
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub sort_text: Option<String>,
}

/// The query that lists a database's columns as rows of table, column, type.
pub fn columns_query(db_type: &str) -> Option<&'static str> {
    match db_type {
        "sqlite" => Some(
            "SELECT m.name, p.name, p.type FROM sqlite_master m, pragma_table_info(m.name) p
             WHERE m.type IN ('table', 'view') AND m.name NOT LIKE 'sqlite_%' ORDER BY m.name, p.cid",
        ),
        "duckdb" | "postgresql" => Some(
            "SELECT table_name, column_name, data_type FROM information_schema.columns
             WHERE table_schema NOT IN ('information_schema', 'pg_catalog')
             ORDER BY table_name, ordinal_position",
        ),
        "mysql" => Some(
            "SELECT table_name, column_name, data_type FROM information_schema.columns
             WHERE table_schema = DATABASE() ORDER BY table_name, ordinal_position",
        ),
        _ => None,
    }
}

/// Group rows of table, column, type by table.
pub fn schema_from_rows(rows: &[serde_json::Value]) -> SchemaInfo {
    let mut tables: Vec<TableSchema> = vec![];
    for row in rows {
        let text = |i: usize| row[i].as_str().unwrap_or_default().to_string();
        if tables.last().is_none_or(|t| t.name != text(0)) {
            tables.push(TableSchema {
                name: text(0),
                columns: vec![],
                row_count: None,
            });
        }
        if let Some(table) = tables.last_mut() {
            table.columns.push(ColumnSchema {
                name: text(1),
                data_type: text(2),
                nullable: true,
            });
        }
    }
    SchemaInfo { tables }
}

/// Generate autocomplete suggestions from schema
///
/// `text` is what is written before the cursor; only its last word counts,
/// with the table in front of it if there is one (`orders.am`).
pub fn generate_suggestions(schema: &SchemaInfo, text: &str) -> Vec<CompletionSuggestion> {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    let start = text.trim_end_matches(part).len();
    let prefix = &text[start..];
    let mut suggestions = Vec::new();

    // Add SQL keywords
    let keywords = vec![
        ("SELECT", "SQL keyword"),
        ("FROM", "SQL keyword"),
        ("WHERE", "SQL keyword"),
        ("JOIN", "SQL keyword"),
        ("LEFT JOIN", "SQL keyword"),
        ("INNER JOIN", "SQL keyword"),
        ("ORDER BY", "SQL keyword"),
        ("GROUP BY", "SQL keyword"),
        ("HAVING", "SQL keyword"),
        ("LIMIT", "SQL keyword"),
        ("OFFSET", "SQL keyword"),
        ("UNION", "SQL keyword"),
        ("INSERT INTO", "SQL keyword"),
        ("UPDATE", "SQL keyword"),
        ("DELETE FROM", "SQL keyword"),
        ("CREATE TABLE", "SQL keyword"),
        ("DROP TABLE", "SQL keyword"),
        ("ALTER TABLE", "SQL keyword"),
        ("AS", "SQL keyword"),
        ("ON", "SQL keyword"),
        ("AND", "SQL keyword"),
        ("OR", "SQL keyword"),
        ("NOT", "SQL keyword"),
        ("IN", "SQL keyword"),
        ("EXISTS", "SQL keyword"),
        ("CASE", "SQL keyword"),
        ("WHEN", "SQL keyword"),
        ("THEN", "SQL keyword"),
        ("ELSE", "SQL keyword"),
        ("END", "SQL keyword"),
        ("DISTINCT", "SQL keyword"),
        ("CAST", "SQL keyword"),
    ];

    for (keyword, detail) in keywords {
        if keyword.to_lowercase().starts_with(&prefix.to_lowercase()) {
            suggestions.push(CompletionSuggestion {
                label: keyword.to_string(),
                kind: "keyword".to_string(),
                detail: Some(detail.to_string()),
                documentation: None,
                sort_text: Some(format!("0_{}", keyword)), // Sort keywords first
            });
        }
    }

    // Add functions
    let functions = vec![
        ("COUNT", "Aggregate function", "COUNT(column)"),
        ("SUM", "Aggregate function", "SUM(column)"),
        ("AVG", "Aggregate function", "AVG(column)"),
        ("MIN", "Aggregate function", "MIN(column)"),
        ("MAX", "Aggregate function", "MAX(column)"),
        (
            "COUNT DISTINCT",
            "Aggregate function",
            "COUNT(DISTINCT column)",
        ),
        (
            "COALESCE",
            "Scalar function",
            "COALESCE(value1, value2, ...)",
        ),
        ("UPPER", "String function", "UPPER(string)"),
        ("LOWER", "String function", "LOWER(string)"),
        ("LENGTH", "String function", "LENGTH(string)"),
        (
            "SUBSTRING",
            "String function",
            "SUBSTRING(string, start, length)",
        ),
        ("TRIM", "String function", "TRIM(string)"),
        ("REPLACE", "String function", "REPLACE(string, from, to)"),
        ("ROUND", "Math function", "ROUND(number, decimals)"),
        ("ABS", "Math function", "ABS(number)"),
        ("CEIL", "Math function", "CEIL(number)"),
        ("FLOOR", "Math function", "FLOOR(number)"),
        ("DATE", "Date function", "DATE(value)"),
        ("NOW", "Date function", "NOW()"),
        ("EXTRACT", "Date function", "EXTRACT(unit FROM date)"),
    ];

    for (func, kind, doc) in functions {
        if func.to_lowercase().starts_with(&prefix.to_lowercase()) {
            suggestions.push(CompletionSuggestion {
                label: func.to_string(),
                kind: "function".to_string(),
                detail: Some(kind.to_string()),
                documentation: Some(doc.to_string()),
                sort_text: Some(format!("1_{}", func)), // Sort functions second
            });
        }
    }

    // Add tables from schema
    for table in &schema.tables {
        if table
            .name
            .to_lowercase()
            .starts_with(&prefix.to_lowercase())
        {
            suggestions.push(CompletionSuggestion {
                label: table.name.clone(),
                kind: "table".to_string(),
                detail: Some(format!("{} columns", table.columns.len())),
                documentation: None,
                sort_text: Some(format!("2_{}", table.name)), // Sort tables third
            });
        }
    }

    // Add columns: of the table named before the dot, or of any table.
    let (table_name, column) = match prefix.rsplit_once('.') {
        Some((table, column)) => (Some(table), column),
        None => (None, prefix),
    };
    let column = column.to_lowercase();
    for table in &schema.tables {
        let wanted = match table_name {
            Some(name) => table.name.eq_ignore_ascii_case(name),
            None => !column.is_empty(),
        };
        if !wanted {
            continue;
        }
        for col in &table.columns {
            let known = suggestions
                .iter()
                .any(|s| s.kind == "column" && s.label == col.name);
            if !known && col.name.to_lowercase().starts_with(&column) {
                suggestions.push(CompletionSuggestion {
                    label: col.name.clone(),
                    kind: "column".to_string(),
                    detail: Some(format!("{} ({})", col.data_type, table.name)),
                    documentation: None,
                    sort_text: Some(format!("3_{}", col.name)), // Sort columns last
                });
            }
        }
    }

    // Sort by sort_text
    suggestions.sort_by(|a, b| {
        let a_sort = a.sort_text.as_ref().unwrap_or(&a.label);
        let b_sort = b.sort_text.as_ref().unwrap_or(&b.label);
        a_sort.cmp(b_sort)
    });

    suggestions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_grouped_and_suggested() {
        let rows = [
            serde_json::json!(["orders", "id", "INTEGER"]),
            serde_json::json!(["orders", "amount", "REAL"]),
            serde_json::json!(["people", "id", "INTEGER"]),
        ];
        let schema = schema_from_rows(&rows);
        assert_eq!(schema.tables.len(), 2);
        let found = generate_suggestions(&schema, "am");
        assert!(found.iter().any(|s| s.label == "amount"));
        let found = generate_suggestions(&schema, "SELECT people.");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, "id");
        let found = generate_suggestions(&schema, "ord");
        assert!(found.iter().any(|s| s.kind == "table"));
    }

    #[test]
    fn test_keyword_suggestions() {
        let schema = SchemaInfo { tables: vec![] };
        let suggestions = generate_suggestions(&schema, "SEL");

        assert!(suggestions.iter().any(|s| s.label == "SELECT"));
        assert!(suggestions.iter().all(|s| s.kind == "keyword"));
    }

    #[test]
    fn test_function_suggestions() {
        let schema = SchemaInfo { tables: vec![] };
        let suggestions = generate_suggestions(&schema, "CO");

        assert!(suggestions.iter().any(|s| s.label == "COUNT"));
        assert!(suggestions.iter().any(|s| s.label == "COALESCE"));
    }

    #[test]
    fn test_case_insensitive() {
        let schema = SchemaInfo { tables: vec![] };
        let suggestions_upper = generate_suggestions(&schema, "SEL");
        let suggestions_lower = generate_suggestions(&schema, "sel");

        assert_eq!(suggestions_upper.len(), suggestions_lower.len());
    }

    #[test]
    fn test_suggestions_sorted() {
        let schema = SchemaInfo { tables: vec![] };
        let suggestions = generate_suggestions(&schema, "");

        // Check that keywords come before functions
        let mut last_sort = String::new();
        for suggestion in suggestions {
            if let Some(sort) = &suggestion.sort_text {
                assert!(sort >= &last_sort);
                last_sort = sort.clone();
            }
        }
    }
}
