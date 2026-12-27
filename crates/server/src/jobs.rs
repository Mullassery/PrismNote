use serde::{Deserialize, Serialize};

/// How a job is triggered.
/// - `manual`: only when "Run now" is pressed.
/// - `interval`: every `minutes`.
/// - `daily`: once per day at `time` ("HH:MM", 24h, server-local).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Schedule {
    pub kind: String,
    #[serde(default)]
    pub minutes: Option<u64>,
    #[serde(default)]
    pub time: Option<String>,
}

impl Default for Schedule {
    fn default() -> Self {
        Schedule {
            kind: "manual".into(),
            minutes: None,
            time: None,
        }
    }
}

/// One execution of a job.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobRun {
    pub started_at: String,
    pub finished_at: String,
    pub status: String, // "success" | "failed"
    pub cells_ok: usize,
    pub cells_failed: usize,
    pub log: String,
}

/// A cell to run. In JSON it can be just its source, as all once were.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "JobCellJson")]
pub struct JobCell {
    pub source: String,
    /// Language picked for the cell. Python if absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Saved database a SQL cell queries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sql_connection: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum JobCellJson {
    Source(String),
    Cell {
        source: String,
        #[serde(default)]
        language: Option<String>,
        #[serde(default)]
        sql_connection: Option<String>,
    },
}

impl From<String> for JobCell {
    fn from(source: String) -> Self {
        JobCell {
            source,
            ..Default::default()
        }
    }
}

impl From<JobCellJson> for JobCell {
    fn from(json: JobCellJson) -> Self {
        match json {
            JobCellJson::Source(source) => source.into(),
            JobCellJson::Cell {
                source,
                language,
                sql_connection,
            } => JobCell {
                source,
                language,
                sql_connection,
            },
        }
    }
}

/// A saved notebook (snapshot of its code cells) that can be run as a unit and,
/// optionally, on a schedule — like an Airflow DAG run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub name: String,
    pub cells: Vec<JobCell>, // code cells, in order
    #[serde(default)]
    pub schedule: Schedule,
    pub created_at: String,
    #[serde(default)]
    pub last_run: Option<String>,
    #[serde(default)]
    pub last_status: Option<String>,
    #[serde(default)]
    pub runs: Vec<JobRun>, // most-recent-last, capped
}

pub fn jobs_path() -> String {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string());
    format!("{}/.prismnote/jobs.json", home)
}

pub fn load_jobs() -> Vec<Job> {
    std::fs::read_to_string(jobs_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_jobs(jobs: &[Job]) {
    if let Ok(json) = serde_json::to_string_pretty(jobs) {
        let path = jobs_path();
        if let Some(dir) = std::path::Path::new(&path).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_saved_before_cells_had_languages_still_load() {
        let cells: Vec<JobCell> =
            serde_json::from_str(r#"["x = 1", {"source": "ls", "language": "bash"}]"#).unwrap();
        assert_eq!(cells[0], "x = 1".to_string().into());
        assert_eq!(cells[1].language.as_deref(), Some("bash"));
    }
}
