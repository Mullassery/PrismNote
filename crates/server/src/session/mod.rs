use anyhow::Result;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

/// How long a sign-in lasts.
pub const SESSION_DAYS: i64 = 7;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionData {
    pub session_id: String,
    pub user_id: String,
    pub created_at: String,
    pub expires_at: String,
    pub last_activity: String,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub is_active: bool,
}

pub struct SessionManager {
    pool: SqlitePool,
}

impl SessionManager {
    pub fn new(pool: SqlitePool) -> Self {
        SessionManager { pool }
    }

    /// Create a new session for a user
    pub async fn create_session(
        &self,
        user_id: &str,
        ip_address: Option<String>,
        user_agent: Option<String>,
    ) -> Result<SessionData> {
        let session_id = format!("sess-{}", Uuid::new_v4());
        let now = Utc::now();
        let expiry = now + Duration::days(SESSION_DAYS);

        sqlx::query(
            "INSERT INTO sessions (session_id, user_id, jwt_token, created_at, expires_at, last_activity, ip_address, user_agent, is_active)
             VALUES (?, ?, '', ?, ?, ?, ?, ?, 1)"
        )
        .bind(&session_id)
        .bind(user_id)
        .bind(now.to_rfc3339())
        .bind(expiry.to_rfc3339())
        .bind(now.to_rfc3339())
        .bind(&ip_address)
        .bind(&user_agent)
        .execute(&self.pool)
        .await?;

        Ok(SessionData {
            session_id,
            user_id: user_id.to_string(),
            created_at: now.to_rfc3339(),
            expires_at: expiry.to_rfc3339(),
            last_activity: now.to_rfc3339(),
            ip_address,
            user_agent,
            is_active: true,
        })
    }

    /// Validate a session (check if active and not expired)
    pub async fn validate_session(&self, session_id: &str) -> Result<bool> {
        let row: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sessions WHERE session_id = ? AND is_active = 1 AND julianday(expires_at) > julianday('now')"
        )
        .bind(session_id)
        .fetch_one(&self.pool)
        .await?;

        Ok(row.0 > 0)
    }

    /// Get session by ID
    pub async fn get_session(&self, session_id: &str) -> Result<Option<SessionData>> {
        let row = sqlx::query_as::<_, (String, String, String, String, String, Option<String>, Option<String>, bool)>(
            "SELECT session_id, user_id, created_at, expires_at, last_activity, ip_address, user_agent, is_active
             FROM sessions WHERE session_id = ?"
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| SessionData {
            session_id: r.0,
            user_id: r.1,
            created_at: r.2,
            expires_at: r.3,
            last_activity: r.4,
            ip_address: r.5,
            user_agent: r.6,
            is_active: r.7,
        }))
    }

    /// Update last activity time for a session
    pub async fn update_activity(&self, session_id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET last_activity = datetime('now') WHERE session_id = ?")
            .bind(session_id)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    /// Revoke a session (logout)
    pub async fn revoke_session(&self, session_id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET is_active = 0 WHERE session_id = ?")
            .bind(session_id)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    /// Revoke all sessions for a user
    pub async fn revoke_user_sessions(&self, user_id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET is_active = 0 WHERE user_id = ?")
            .bind(user_id)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    /// Get active sessions for a user
    pub async fn get_user_sessions(&self, user_id: &str) -> Result<Vec<SessionData>> {
        let rows = sqlx::query_as::<_, (String, String, String, String, String, Option<String>, Option<String>, bool)>(
            "SELECT session_id, user_id, created_at, expires_at, last_activity, ip_address, user_agent, is_active
             FROM sessions WHERE user_id = ? AND is_active = 1 AND julianday(expires_at) > julianday('now')"
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| SessionData {
                session_id: r.0,
                user_id: r.1,
                created_at: r.2,
                expires_at: r.3,
                last_activity: r.4,
                ip_address: r.5,
                user_agent: r.6,
                is_active: r.7,
            })
            .collect())
    }

    /// Cleanup expired sessions (run periodically)
    pub async fn cleanup_expired(&self) -> Result<u64> {
        let result =
            sqlx::query("UPDATE sessions SET is_active = 0 WHERE julianday(expires_at) <= julianday('now')")
                .execute(&self.pool)
                .await?;

        Ok(result.rows_affected())
    }

    /// Enforce concurrent session limit for a user (max N sessions)
    pub async fn enforce_session_limit(&self, user_id: &str, max_sessions: i64) -> Result<()> {
        let sessions = sqlx::query_as::<_, (String,)>(
            "SELECT session_id FROM sessions WHERE user_id = ? AND is_active = 1 AND julianday(expires_at) > julianday('now')
             ORDER BY last_activity DESC"
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        // Revoke older sessions if limit exceeded
        if sessions.len() > max_sessions as usize {
            for session in sessions.iter().skip(max_sessions as usize) {
                self.revoke_session(&session.0).await?;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sessions_end_when_revoked_or_expired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let pool = crate::db::init::initialize_database(path.to_str().unwrap())
            .await
            .unwrap();
        let manager = SessionManager::new(pool.clone());
        let session = manager.create_session("local", None, None).await.unwrap();
        let id = &session.session_id;
        assert!(manager.validate_session(id).await.unwrap());
        assert_eq!(manager.get_user_sessions("local").await.unwrap().len(), 1);

        // Expired a minute ago, so still today.
        sqlx::query("UPDATE sessions SET expires_at = ?")
            .bind((Utc::now() - Duration::minutes(1)).to_rfc3339())
            .execute(&pool)
            .await
            .unwrap();
        assert!(!manager.validate_session(id).await.unwrap());

        let session = manager.create_session("local", None, None).await.unwrap();
        manager.revoke_session(&session.session_id).await.unwrap();
        assert!(!manager.validate_session(&session.session_id).await.unwrap());
    }
}
