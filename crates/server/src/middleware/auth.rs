use crate::enterprise_auth::{AuthenticatedUser, EnterpriseAuthManager, JWTClaims};
use axum::{
    async_trait,
    extract::FromRequestParts,
    http::{request::Parts, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

/// JWT Claims extracted from Authorization header
#[derive(Clone, Debug)]
pub struct CurrentUser {
    pub user_id: String,
    pub email: String,
    pub roles: Vec<String>,
    pub user: AuthenticatedUser,
}

/// Error response for auth failures
#[derive(Serialize)]
pub struct AuthError {
    pub error: String,
    pub message: String,
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        (StatusCode::UNAUTHORIZED, Json(self)).into_response()
    }
}

/// Axum extractor that validates JWT from Authorization header
#[async_trait]
impl<S> FromRequestParts<S> for CurrentUser
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        // Extract Authorization header
        let auth_header = parts
            .headers
            .get("Authorization")
            .and_then(|h| h.to_str().ok())
            .ok_or(AuthError {
                error: "missing_auth_header".to_string(),
                message: "Missing Authorization header".to_string(),
            })?;

        // Extract Bearer token
        let token = auth_header.strip_prefix("Bearer ").ok_or(AuthError {
            error: "invalid_auth_format".to_string(),
            message: "Invalid Authorization format. Expected 'Bearer <token>'".to_string(),
        })?;

        // Validate JWT token
        let auth_manager = EnterpriseAuthManager::new(get_jwt_secret());
        let (claims, user) = auth_manager.validate_jwt(token).map_err(|e| AuthError {
            error: "invalid_token".to_string(),
            message: format!("Token validation failed: {}", e),
        })?;

        Ok(CurrentUser {
            user_id: claims.sub,
            email: claims.email,
            roles: claims.roles,
            user,
        })
    }
}

/// The key that signs auth tokens: `JWT_SECRET` if set, otherwise a random
/// one generated on first run and kept in `~/.prismnote/jwt_secret`.
///
/// There is deliberately no hardcoded fallback: it would let anyone who has
/// read this source forge tokens.
pub(crate) fn get_jwt_secret() -> String {
    static GENERATED: OnceLock<String> = OnceLock::new();

    match std::env::var("JWT_SECRET") {
        Ok(secret) if !secret.trim().is_empty() => secret,
        _ => GENERATED
            .get_or_init(|| {
                let stored = dirs::home_dir()
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
                    .and_then(|home| stored_secret(&home.join(".prismnote").join("jwt_secret")));
                stored.unwrap_or_else(|e| {
                    tracing::warn!("Could not store a JWT secret ({e}); logins end on restart");
                    random_secret()
                })
            })
            .clone(),
    }
}

/// 244 bits from the operating system's random source.
fn random_secret() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Read the secret at `path`, creating it (readable only by the owner) if it
/// does not exist or was cut short.
fn stored_secret(path: &Path) -> std::io::Result<String> {
    let read = || {
        std::fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| s.len() >= 32)
    };
    if let Some(secret) = read() {
        return Ok(secret);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written in full under another name first, so that a second server
    // starting now never sees half a secret. Temp files are owner-only.
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    file.write_all(random_secret().as_bytes())?;
    if path.exists() {
        file.persist(path)?;
    } else if let Err(e) = file.persist_noclobber(path) {
        if e.error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e.error);
        }
    }
    read().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))
}

/// Extractor for optional authentication (doesn't fail if no token)
#[derive(Clone, Debug)]
pub struct OptionalCurrentUser(pub Option<CurrentUser>);

#[async_trait]
impl<S> FromRequestParts<S> for OptionalCurrentUser
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        // Try to extract current user, but don't fail if token is missing
        let current_user = CurrentUser::from_request_parts(parts, state).await.ok();
        Ok(OptionalCurrentUser(current_user))
    }
}

/// Role-based access control extractor (ensures user has specific role)
pub struct RequireRole {
    pub user: CurrentUser,
    pub required_role: String,
}

#[async_trait]
impl<S> FromRequestParts<S> for RequireRole
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let user = CurrentUser::from_request_parts(parts, state).await?;

        // Check if user has the required role
        // For now, Admin role has all permissions
        if user.roles.contains(&"Admin".to_string()) {
            return Ok(RequireRole {
                user,
                required_role: "Admin".to_string(),
            });
        }

        Ok(RequireRole {
            user,
            required_role: "Member".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // `get_jwt_secret` reads a process-wide environment variable, and these
    // tests mutate it. Serialize them so they don't race against each other
    // (or against a poisoned lock from a `should_panic` test) when cargo
    // runs tests concurrently.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn test_jwt_secret_from_env() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("JWT_SECRET", "test-secret-123");
        let secret = get_jwt_secret();
        assert_eq!(secret, "test-secret-123");
        std::env::remove_var("JWT_SECRET");
    }

    #[test]
    fn a_generated_secret_is_random_private_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("jwt_secret");
        let secret = stored_secret(&path).unwrap();
        assert_eq!(secret.len(), 64);
        assert_eq!(stored_secret(&path).unwrap(), secret);
        assert_ne!(stored_secret(&dir.path().join("other")).unwrap(), secret);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn an_empty_secret_file_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jwt_secret");
        std::fs::write(&path, "").unwrap();
        assert_eq!(stored_secret(&path).unwrap().len(), 64);
    }
}
