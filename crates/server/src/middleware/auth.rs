use crate::enterprise_auth::{EnterpriseAuthManager, JWTClaims};
use crate::AppState;
use axum::{
    async_trait,
    extract::{FromRequestParts, Request, State},
    http::{header, request::Parts, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use sqlx::SqlitePool;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// The built-in user that requests without a token act as.
pub const LOCAL_USER: &str = "local";
/// The cookie that keeps a browser signed in.
pub const COOKIE: &str = "prismnote_session";

/// Who is making the request. Set by [`authenticate`].
#[derive(Clone, Debug)]
pub struct CurrentUser {
    pub user_id: String,
    pub email: String,
    pub roles: Vec<String>,
    /// `None` for the local user, who has no session.
    pub session_id: Option<String>,
}

impl CurrentUser {
    fn local() -> Self {
        CurrentUser {
            user_id: LOCAL_USER.to_string(),
            email: LOCAL_USER.to_string(),
            roles: vec!["Admin".to_string()],
            session_id: None,
        }
    }

    pub fn is_admin(&self) -> bool {
        self.roles.iter().any(|r| r == "Admin")
    }
}

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for CurrentUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let user = parts.extensions.get::<CurrentUser>().cloned();
        user.ok_or_else(|| refuse(StatusCode::UNAUTHORIZED, "Please sign in"))
    }
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// Whether every request needs an account: `PRISMNOTE_REQUIRE_LOGIN=1`.
pub fn login_required() -> bool {
    std::env::var("PRISMNOTE_REQUIRE_LOGIN")
        .is_ok_and(|v| !matches!(v.trim().to_lowercase().as_str(), "" | "0" | "false" | "no"))
}

/// The user a token belongs to, if its session is still open. The role is
/// read afresh, so changing it takes effect at once.
pub async fn session_user(pool: &SqlitePool, claims: &JWTClaims) -> Option<CurrentUser> {
    let (user_id, email, role): (String, String, String) = sqlx::query_as(
        "SELECT u.user_id, u.email, u.role FROM sessions s JOIN users u ON u.user_id = s.user_id
         WHERE s.session_id = ? AND u.user_id = ? AND s.is_active = 1 AND u.is_active = 1
         AND julianday(s.expires_at) > julianday('now')",
    )
    .bind(&claims.sid)
    .bind(&claims.sub)
    .fetch_optional(pool)
    .await
    .ok()??;
    Some(CurrentUser {
        user_id,
        email,
        roles: vec![role],
        session_id: Some(claims.sid.clone()),
    })
}

fn cookie_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

/// Work out who is asking, refuse those who must sign in first, and keep
/// accounts out of notebooks that are not shared with them.
pub async fn authenticate(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    // Paths here have no /api prefix: this runs inside the nested router.
    let path = req.uri().path().to_string();
    match identify(&state.db_pool, req.headers(), login_required()).await {
        Ok(Some(user)) => {
            if let Err(refused) = check_notebook_path(&state, &user, req.method(), &path).await {
                return refused;
            }
            req.extensions_mut().insert(user);
        }
        Ok(None) if is_open(&path) => {}
        Ok(None) => return refuse(StatusCode::UNAUTHORIZED, "Please sign in"),
        Err(message) => return refuse(StatusCode::UNAUTHORIZED, message),
    }
    next.run(req).await
}

/// What can be reached without signing in when that is required.
fn is_open(path: &str) -> bool {
    matches!(
        path,
        "/auth/status" | "/auth/register" | "/auth/login" | "/auth/google" | "/auth/refresh"
    )
}

/// `Ok(None)`: nobody, and signing in is required.
async fn identify(
    pool: &SqlitePool,
    headers: &HeaderMap,
    required: bool,
) -> Result<Option<CurrentUser>, &'static str> {
    let manager = EnterpriseAuthManager::new(get_jwt_secret());
    // A token that was sent on purpose must be good, even if none is needed.
    if let Some(value) = headers.get(header::AUTHORIZATION) {
        let token = value.to_str().ok().and_then(|v| v.strip_prefix("Bearer "));
        let claims = token.and_then(|t| manager.validate_jwt(t, "access").ok());
        let user = match &claims {
            Some(claims) => session_user(pool, claims).await,
            None => None,
        };
        return user.map(Some).ok_or("Invalid or expired token");
    }
    if let Some(claims) = cookie_token(headers).and_then(|t| manager.validate_jwt(t, "cookie").ok())
    {
        if let Some(user) = session_user(pool, &claims).await {
            return Ok(Some(user));
        }
    }
    Ok((!required).then(CurrentUser::local))
}

/// For `/notebooks/<id>...`: refuse an account without access to it.
async fn check_notebook_path(
    state: &AppState,
    user: &CurrentUser,
    method: &Method,
    path: &str,
) -> Result<(), Response> {
    let mut parts = path.trim_start_matches('/').split('/');
    let id = match (parts.next(), parts.next()) {
        (Some("notebooks"), Some(id)) if !id.is_empty() && id != "accessible" => id,
        _ => return Ok(()),
    };
    if user.is_admin() {
        return Ok(());
    }
    let id = urlencoding::decode(id)
        .map_err(|_| refuse(StatusCode::BAD_REQUEST, "Invalid notebook id"))?;
    let pool = &state.db_pool;
    if crate::api::notebook_exists(state, &id) {
        super::ownership::claim_for_local(pool, &id)
            .await
            .map_err(|_| refuse(StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?;
    }
    let permission = super::check_notebook_permission(pool, &user.user_id, &id).await;
    let whole = parts.next().is_none();
    let allowed = permission.is_ok_and(|p| match *method {
        Method::GET | Method::HEAD => p.can_read(),
        Method::DELETE if whole => p.can_delete(),
        _ => p.can_write(),
    });
    if allowed {
        Ok(())
    } else {
        Err(refuse(
            StatusCode::FORBIDDEN,
            "This notebook is not shared with you",
        ))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // `get_jwt_secret` reads a process-wide environment variable, and these
    // tests mutate it. Serialize them so they don't race against each other
    // (or against a poisoned lock from a `should_panic` test) when cargo
    // runs tests concurrently.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[tokio::test]
    async fn tokens_work_only_while_their_session_does() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let pool = crate::db::init::initialize_database(path.to_str().unwrap())
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (user_id, email, password_hash, display_name) VALUES ('u', 'u@x', '', 'U')")
            .execute(&pool)
            .await
            .unwrap();
        let sessions = crate::session::SessionManager::new(pool.clone());
        let session = sessions.create_session("u", None, None).await.unwrap();
        let claims = JWTClaims {
            sub: "u".to_string(),
            sid: session.session_id.clone(),
            kind: "access".to_string(),
            exp: 0,
            iat: 0,
        };
        let user = session_user(&pool, &claims).await.unwrap();
        assert!(!user.is_admin());

        // Nobody else's session will do.
        let other = JWTClaims {
            sub: "local".to_string(),
            sid: session.session_id.clone(),
            ..claims
        };
        assert!(session_user(&pool, &other).await.is_none());
        let claims = JWTClaims {
            sub: "u".to_string(),
            ..other
        };
        sessions.revoke_session(&session.session_id).await.unwrap();
        assert!(session_user(&pool, &claims).await.is_none());
    }

    #[tokio::test]
    async fn no_token_means_the_owner_unless_sign_in_is_required() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let none = HeaderMap::new();
        let user = identify(&pool, &none, false).await.unwrap().unwrap();
        assert!(user.is_admin() && user.user_id == LOCAL_USER);
        assert!(identify(&pool, &none, true).await.unwrap().is_none());

        let mut bad = HeaderMap::new();
        bad.insert(header::AUTHORIZATION, "Bearer nonsense".parse().unwrap());
        assert!(identify(&pool, &bad, false).await.is_err());
        assert!(is_open("/auth/login") && !is_open("/fs/read") && !is_open("/auth/me"));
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
