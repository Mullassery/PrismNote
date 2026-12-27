//! dbt and Airflow, through the tools themselves.

use crate::airflow_integration::AirflowManager;
use crate::dbt_integration::{DbtManager, DbtProject};
use crate::middleware::CurrentUser;
use crate::workspace::{fail, Failure};
use axum::{
    extract::{Path, Query},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

type Reply = Result<Json<Value>, Failure>;

/// These run commands with the computer account's rights.
fn admin(user: &CurrentUser) -> Result<(), Failure> {
    if user.is_admin() {
        Ok(())
    } else {
        Err(fail(StatusCode::FORBIDDEN, "Administrator required"))
    }
}

fn setting(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

// ── dbt ──────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct DbtRequest {
    /// The dbt project's folder. Default: `PRISMNOTE_DBT_PROJECT`.
    project_path: Option<String>,
    target: Option<String>,
    /// Which models to run, as in `dbt run --select`.
    select: Option<String>,
}

fn dbt(user: &CurrentUser, req: &DbtRequest) -> Result<DbtManager, Failure> {
    admin(user)?;
    let bad = |message: &str| fail(StatusCode::BAD_REQUEST, message);
    let folder = req
        .project_path
        .clone()
        .or_else(|| setting("PRISMNOTE_DBT_PROJECT"))
        .ok_or_else(|| {
            bad("Which dbt project? Send project_path, or start PrismNote with PRISMNOTE_DBT_PROJECT set to its folder")
        })?;
    let path = std::path::Path::new(&folder);
    if !path.join("dbt_project.yml").is_file() {
        return Err(bad(&format!("There is no dbt_project.yml in {folder}")));
    }
    let dashed = |value: &Option<String>| value.as_deref().is_some_and(|v| v.starts_with('-'));
    if dashed(&req.target) || dashed(&req.select) {
        return Err(bad("target and select cannot start with a dash"));
    }
    // Where dbt itself looks: the project, then ~/.dbt.
    let profiles_dir = setting("DBT_PROFILES_DIR").unwrap_or_else(|| {
        if path.join("profiles.yml").is_file() {
            folder.clone()
        } else {
            let home = dirs::home_dir().unwrap_or_default();
            home.join(".dbt").to_string_lossy().to_string()
        }
    });
    Ok(DbtManager::new(DbtProject {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
        path: folder,
        profiles_dir,
        target: req.target.clone().unwrap_or_default(),
    }))
}

fn failed(message: String) -> Failure {
    fail(StatusCode::BAD_GATEWAY, message)
}

pub async fn list_dbt_models(user: CurrentUser, Query(req): Query<DbtRequest>) -> Reply {
    let models = dbt(&user, &req)?.list_models().await.map_err(failed)?;
    Ok(Json(json!({ "models": models })))
}

/// Run the models and wait for the result.
pub async fn run_dbt_models(user: CurrentUser, Json(req): Json<DbtRequest>) -> Reply {
    let manager = dbt(&user, &req)?;
    let result = manager.run_dbt(req.select).await.map_err(failed)?;
    Ok(Json(json!(result)))
}

pub async fn run_dbt_tests(user: CurrentUser, Json(req): Json<DbtRequest>) -> Reply {
    let tests = dbt(&user, &req)?.run_tests().await.map_err(failed)?;
    let count = |status: &str| tests.iter().filter(|t| t.status == status).count();
    Ok(Json(json!({
        "tests_passed": count("pass"),
        "tests_failed": count("fail"),
        "tests": tests,
    })))
}

/// Starting points for a new dbt project's two settings files.
pub async fn get_dbt_project_yml() -> Json<Value> {
    Json(json!({
        "project_yml": DbtManager::generate_dbt_project_yml("prismnote"),
        "profiles_yml": DbtManager::generate_profiles_yml(),
    }))
}

// ── Airflow ──────────────────────────────────────────────────────────────────

fn airflow(user: &CurrentUser) -> Result<AirflowManager, Failure> {
    admin(user)?;
    let url = setting("AIRFLOW_URL").ok_or_else(|| {
        fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Airflow is not set up. Start PrismNote with AIRFLOW_URL, and AIRFLOW_TOKEN or AIRFLOW_USER and AIRFLOW_PASSWORD",
        )
    })?;
    let manager = AirflowManager::new(url, setting("AIRFLOW_TOKEN"));
    Ok(
        match (setting("AIRFLOW_USER"), setting("AIRFLOW_PASSWORD")) {
            (Some(name), Some(password)) => manager.with_password(name, password),
            _ => manager,
        },
    )
}

/// Airflow's own rule for the names of DAGs and runs, which also keeps them
/// from changing the address or the generated code they are put in.
fn check_id(id: &str) -> Result<(), Failure> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "_-.".contains(c);
    if !id.is_empty() && id.chars().all(ok) && !id.starts_with('.') {
        Ok(())
    } else {
        Err(fail(
            StatusCode::BAD_REQUEST,
            "A DAG's name can only have letters, digits, dashes, dots and underscores",
        ))
    }
}

pub async fn list_airflow_dags(user: CurrentUser) -> Reply {
    let dags = airflow(&user)?.list_dags().await.map_err(failed)?;
    Ok(Json(json!({ "dags": dags })))
}

pub async fn trigger_airflow_dag(user: CurrentUser, Path(dag_id): Path<String>) -> Reply {
    check_id(&dag_id)?;
    let run = airflow(&user)?.trigger_dag(&dag_id).await.map_err(failed)?;
    Ok(Json(json!(run)))
}

/// The newest run of a DAG.
pub async fn get_airflow_dag_status(user: CurrentUser, Path(dag_id): Path<String>) -> Reply {
    check_id(&dag_id)?;
    let run = airflow(&user)?.latest_run(&dag_id).await.map_err(failed)?;
    Ok(Json(json!({ "dag_id": dag_id, "latest_run": run })))
}

#[derive(Deserialize)]
pub struct GenerateDagRequest {
    dag_name: String,
}

/// A DAG with empty steps to fill in. To run a job's cells, see
/// `/jobs/:id/airflow-dag`.
pub async fn generate_airflow_dag(Json(req): Json<GenerateDagRequest>) -> Reply {
    check_id(&req.dag_name)?;
    Ok(Json(json!({
        "dag_code": AirflowManager::generate_python_dag(&req.dag_name),
    })))
}

// ── Not built ────────────────────────────────────────────────────────────────

/// PrismNote only answers on this computer's own address, so a copy in a
/// container or cluster could not be reached.
pub async fn hosting_not_supported() -> Failure {
    fail(
        StatusCode::NOT_IMPLEMENTED,
        "Running PrismNote in Docker or Kubernetes is not supported yet: it only accepts connections from the computer it runs on",
    )
}

pub async fn fine_tuning_not_supported() -> Failure {
    fail(
        StatusCode::NOT_IMPLEMENTED,
        "Running a fine-tuning job is not built yet. No machine was started and nothing was charged",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dag_names_cannot_leave_their_place() {
        for id in ["", "a/b", "a'); import os", "..", "a?b"] {
            assert!(check_id(id).is_err(), "{id}");
        }
        assert!(check_id("etl_daily-2.v1").is_ok());
    }
}
