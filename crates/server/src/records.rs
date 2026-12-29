//! JSON records in the app's database, for features that keep a handful of
//! small things: comments, catalog tables, lineage, quality checks and so on.

use serde::{de::DeserializeOwned, Serialize};
use sqlx::SqlitePool;

/// Add a record, or replace the one with the same kind and id.
pub async fn put<T: Serialize>(
    pool: &SqlitePool,
    kind: &str,
    id: &str,
    scope: &str,
    value: &T,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO records (kind, id, scope, value) VALUES (?, ?, ?, ?)
         ON CONFLICT(kind, id) DO UPDATE SET scope = excluded.scope, value = excluded.value",
    )
    .bind(kind)
    .bind(id)
    .bind(scope)
    .bind(serde_json::to_string(value)?)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get<T: DeserializeOwned>(
    pool: &SqlitePool,
    kind: &str,
    id: &str,
) -> anyhow::Result<Option<T>> {
    let text: Option<String> =
        sqlx::query_scalar("SELECT value FROM records WHERE kind = ? AND id = ?")
            .bind(kind)
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(text.map(|t| serde_json::from_str(&t)).transpose()?)
}

/// Every record of a kind, oldest first.
pub async fn list<T: DeserializeOwned>(pool: &SqlitePool, kind: &str) -> anyhow::Result<Vec<T>> {
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT value FROM records WHERE kind = ? ORDER BY rowid")
            .bind(kind)
            .fetch_all(pool)
            .await?;
    rows.iter().map(|t| Ok(serde_json::from_str(t)?)).collect()
}

pub async fn remove(pool: &SqlitePool, kind: &str, id: &str) -> anyhow::Result<bool> {
    let done = sqlx::query("DELETE FROM records WHERE kind = ? AND id = ?")
        .bind(kind)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Remove everything that belongs to a deleted notebook.
pub async fn remove_scope(pool: &SqlitePool, scope: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM records WHERE scope = ? AND scope != ''")
        .bind(scope)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn records_can_be_replaced_listed_and_removed_with_their_notebook() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let pool = crate::db::init::initialize_database(path.to_str().unwrap())
            .await
            .unwrap();
        put(&pool, "note", "a", "nb1", &"one").await.unwrap();
        put(&pool, "note", "b", "nb2", &"two").await.unwrap();
        put(&pool, "note", "a", "nb1", &"changed").await.unwrap();
        assert_eq!(
            list::<String>(&pool, "note").await.unwrap(),
            ["changed", "two"]
        );
        assert!(list::<String>(&pool, "other").await.unwrap().is_empty());
        remove_scope(&pool, "").await.unwrap();
        remove_scope(&pool, "nb1").await.unwrap();
        assert_eq!(get::<String>(&pool, "note", "a").await.unwrap(), None);
        assert!(remove(&pool, "note", "b").await.unwrap());
        assert!(!remove(&pool, "note", "b").await.unwrap());
    }
}
