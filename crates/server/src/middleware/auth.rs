use crate::enterprise_auth::{AuthenticatedUser, EnterpriseAuthManager, JWTClaims};
use axum::{
    async_trait,
    extract::FromRequestParts,
    http::{request::Parts, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;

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

/// Get JWT secret from environment.
///
/// Fails fast (panics with a clear message) if `JWT_SECRET` is not set,
/// rather than silently falling back to a hardcoded default. A hardcoded
/// fallback would make every JWT issued by a deployment that forgot to set
/// this variable forgeable by anyone who has read this repo's source.
pub(crate) fn get_jwt_secret() -> String {
    std::env::var("JWT_SECRET").unwrap_or_else(|_| {
        panic!(
            "JWT_SECRET environment variable is not set. Refusing to start with an insecure, \
             publicly-known default signing key. Set JWT_SECRET to a strong, random secret \
             (e.g. `openssl rand -hex 32`) before starting the server."
        )
    })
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

/// Admin-only extractor: rejects (403) a signed-in user without the
/// `Admin` role. It used to return `Ok` for everyone, so a handler that
/// took it as a guard let any member through.
pub struct RequireRole {
    pub user: CurrentUser,
    pub required_role: String,
}

#[async_trait]
impl<S> FromRequestParts<S> for RequireRole
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let user = CurrentUser::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;

        if user.roles.iter().any(|r| r == "Admin") {
            return Ok(RequireRole {
                user,
                required_role: "Admin".to_string(),
            });
        }
        Err(RoleRejection.into_response())
    }
}

/// Rejection for [`RequireRole`]: the user is signed in but not allowed.
#[derive(Debug)]
pub struct RoleRejection;

impl IntoResponse for RoleRejection {
    fn into_response(self) -> Response {
        (
            StatusCode::FORBIDDEN,
            Json(AuthError {
                error: "forbidden".to_string(),
                message: "this needs the Admin role".to_string(),
            }),
        )
            .into_response()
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

    // The env lock is held across the extractor's await on purpose: it keeps
    // the other JWT_SECRET tests out while this one reads the secret.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn require_role_lets_only_admins_through() {
        use crate::enterprise_auth::UserRole;
        use axum::http::Request;

        let token = {
            let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            std::env::set_var("JWT_SECRET", "test-secret-for-require-role");
            let manager = EnterpriseAuthManager::new(get_jwt_secret());
            move |roles: &[UserRole]| {
                manager
                    .generate_jwt("u1", "u1@example.com", roles)
                    .unwrap()
                    .access_token
            }
        };
        let status = |bearer: Option<String>| async move {
            let mut builder = Request::builder().uri("/");
            if let Some(t) = bearer {
                builder = builder.header("Authorization", format!("Bearer {t}"));
            }
            let (mut parts, _) = builder.body(()).unwrap().into_parts();
            let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            std::env::set_var("JWT_SECRET", "test-secret-for-require-role");
            match RequireRole::from_request_parts(&mut parts, &()).await {
                Ok(r) => {
                    assert_eq!(r.required_role, "Admin");
                    StatusCode::OK
                }
                Err(resp) => resp.status(),
            }
        };
        assert_eq!(
            status(Some(token(&[UserRole::Admin]))).await,
            StatusCode::OK
        );
        assert_eq!(
            status(Some(token(&[UserRole::Member]))).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(status(None).await, StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn test_jwt_secret_from_env() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("JWT_SECRET", "test-secret-123");
        let secret = get_jwt_secret();
        assert_eq!(secret, "test-secret-123");
        std::env::remove_var("JWT_SECRET");
    }

    #[test]
    #[should_panic(expected = "JWT_SECRET environment variable is not set")]
    fn test_jwt_secret_panics_when_unset() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("JWT_SECRET");
        let _ = get_jwt_secret();
    }
}
