//! Accounts and sign-in.
//!
//! PrismNote runs on the user's own computer, so by default there is no
//! sign-in: a request without a token acts as the built-in `local` owner.
//! With `PRISMNOTE_REQUIRE_LOGIN=1`, for a computer that several people use,
//! every request needs an account (see `middleware::auth::authenticate`).

use crate::audit::{log_event, AuditEvent};
use crate::enterprise_auth::EnterpriseAuthManager;
use crate::middleware::auth::{get_jwt_secret, login_required, CurrentUser, COOKIE, LOCAL_USER};
use crate::session::SessionManager;
use crate::AppState;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use std::sync::Arc;
use uuid::Uuid;

const MIN_PASSWORD: usize = 12;
/// bcrypt ignores everything after this many bytes.
const MAX_PASSWORD: usize = 72;

type Failure = (StatusCode, Json<serde_json::Value>);

fn fail(status: StatusCode, message: impl ToString) -> Failure {
    (status, Json(json!({ "error": message.to_string() })))
}

fn internal(e: impl std::fmt::Display) -> Failure {
    tracing::error!("Account operation failed: {e}");
    fail(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong")
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct Account {
    pub user_id: String,
    pub email: String,
    pub password_hash: String,
    pub display_name: String,
    pub role: String,
    pub is_active: bool,
}

#[derive(Serialize)]
struct AuthResponse {
    access_token: String,
    refresh_token: String,
    token_type: &'static str,
    expires_in: u32,
    user: serde_json::Value,
}

fn normalized(email: &str) -> String {
    email.trim().to_lowercase()
}

async fn find_by_email(pool: &SqlitePool, email: &str) -> sqlx::Result<Option<Account>> {
    sqlx::query_as(
        "SELECT user_id, email, password_hash, display_name, role, is_active FROM users WHERE email = ?",
    )
    .bind(normalized(email))
    .fetch_optional(pool)
    .await
}

/// Whether `user` may create an account now. Without required sign-in anyone
/// at this computer can. With it, only the first account is free to make.
async fn may_register(pool: &SqlitePool, user: Option<&CurrentUser>) -> sqlx::Result<bool> {
    Ok(!login_required() || user.is_some_and(CurrentUser::is_admin) || !has_accounts(pool).await?)
}

async fn has_accounts(pool: &SqlitePool) -> sqlx::Result<bool> {
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE user_id NOT IN ('local', 'unknown')")
            .fetch_one(pool)
            .await?;
    Ok(count > 0)
}

/// Store a new account. The first one is the administrator.
async fn insert_account(
    pool: &SqlitePool,
    user_id: String,
    email: &str,
    password_hash: String,
    display_name: String,
) -> Result<Account, Failure> {
    // One statement, so that two first accounts cannot both become Admin.
    let inserted = sqlx::query(
        "INSERT INTO users (user_id, email, password_hash, display_name, role)
         SELECT ?, ?, ?, ?, CASE WHEN EXISTS
             (SELECT 1 FROM users WHERE user_id NOT IN ('local', 'unknown'))
             THEN 'Member' ELSE 'Admin' END",
    )
    .bind(&user_id)
    .bind(normalized(email))
    .bind(password_hash)
    .bind(display_name)
    .execute(pool)
    .await;
    match inserted {
        Ok(_) => {}
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return Err(fail(
                StatusCode::CONFLICT,
                "An account with this email already exists",
            ));
        }
        Err(e) => return Err(internal(e)),
    }
    let account = find_by_email(pool, email).await.map_err(internal)?;
    account.ok_or_else(|| internal("new account not found"))
}

fn tokens(account: &Account, session_id: &str) -> anyhow::Result<AuthResponse> {
    let issued =
        EnterpriseAuthManager::new(get_jwt_secret()).generate_jwt(&account.user_id, session_id)?;
    Ok(AuthResponse {
        access_token: issued.access_token,
        refresh_token: issued.refresh_token,
        token_type: "Bearer",
        expires_in: issued.expires_in,
        user: json!({
            "user_id": account.user_id,
            "email": account.email,
            "display_name": account.display_name,
            "roles": [account.role],
        }),
    })
}

/// Open a session for `account`. The browser gets it as a cookie that page
/// scripts cannot read; other clients use the tokens in the body.
async fn sign_in(
    state: &AppState,
    account: &Account,
    headers: &HeaderMap,
    status: StatusCode,
) -> Result<Response, Failure> {
    let agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let session = SessionManager::new(state.db_pool.clone())
        .create_session(&account.user_id, None, agent)
        .await
        .map_err(internal)?;
    let _ = sqlx::query("UPDATE users SET last_login = CURRENT_TIMESTAMP WHERE user_id = ?")
        .bind(&account.user_id)
        .execute(&state.db_pool)
        .await;
    let event = AuditEvent::new(
        account.user_id.clone(),
        crate::audit::ACTION_LOGIN.to_string(),
    );
    let _ = log_event(&state.db_pool, event).await;
    let body = tokens(account, &session.session_id).map_err(internal)?;
    let cookie = EnterpriseAuthManager::new(get_jwt_secret())
        .cookie_token(&account.user_id, &session.session_id)
        .map_err(internal)?;
    let cookie = format!(
        "{COOKIE}={cookie}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
        crate::session::SESSION_DAYS * 24 * 3600
    );
    Ok((status, [(header::SET_COOKIE, cookie)], Json(body)).into_response())
}

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    pub display_name: Option<String>,
}

pub async fn register(
    State(state): State<Arc<AppState>>,
    user: Option<axum::Extension<CurrentUser>>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> Result<Response, Failure> {
    let user = user.map(|u| u.0);
    if !may_register(&state.db_pool, user.as_ref())
        .await
        .map_err(internal)?
    {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "Only an administrator can add accounts",
        ));
    }
    let email = normalized(&req.email);
    match email.split_once('@') {
        Some((name, domain)) if !name.is_empty() && !domain.is_empty() => {}
        _ => return Err(fail(StatusCode::BAD_REQUEST, "Invalid email address")),
    }
    if req.password.chars().count() < MIN_PASSWORD {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            format!("Password must be at least {MIN_PASSWORD} characters"),
        ));
    }
    if req.password.len() > MAX_PASSWORD {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            format!("Password must be at most {MAX_PASSWORD} bytes"),
        ));
    }
    let password = req.password;
    let hash = tokio::task::spawn_blocking(move || bcrypt::hash(password, bcrypt::DEFAULT_COST))
        .await
        .map_err(internal)?
        .map_err(internal)?;
    let name = req
        .display_name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| email.split('@').next().unwrap_or("User").to_string());
    let id = format!("user-{}", Uuid::new_v4());
    let account = insert_account(&state.db_pool, id, &email, hash, name).await?;
    // An administrator adding someone else stays signed in as themself.
    if user.is_some_and(|u| u.user_id != LOCAL_USER) {
        let user = json!({ "user_id": account.user_id, "email": account.email });
        return Ok((StatusCode::CREATED, Json(json!({ "user": user }))).into_response());
    }
    sign_in(&state, &account, &headers, StatusCode::CREATED).await
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

pub async fn login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Response, Failure> {
    let account = find_by_email(&state.db_pool, &req.email)
        .await
        .map_err(internal)?
        .filter(|a| a.is_active && !a.password_hash.is_empty());
    // Hash something for an unknown email too, or the quick answer would
    // tell which emails have accounts.
    let stored = account
        .as_ref()
        .map(|a| a.password_hash.clone())
        .unwrap_or_else(unknown_user_hash);
    let password = req.password;
    let matches = tokio::task::spawn_blocking(move || bcrypt::verify(password, &stored))
        .await
        .map_err(internal)?
        .unwrap_or(false);
    match account.filter(|_| matches) {
        Some(account) => sign_in(&state, &account, &headers, StatusCode::OK).await,
        None => {
            let event = AuditEvent::new(
                "unknown".to_string(),
                crate::audit::ACTION_FAILED_LOGIN.to_string(),
            )
            .with_error("Invalid credentials")
            .with_details(json!({ "email": normalized(&req.email) }));
            let _ = log_event(&state.db_pool, event).await;
            Err(fail(StatusCode::UNAUTHORIZED, "Invalid email or password"))
        }
    }
}

/// The hash of a password that nobody knows.
fn unknown_user_hash() -> String {
    static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HASH.get_or_init(|| {
        bcrypt::hash(Uuid::new_v4().to_string(), bcrypt::DEFAULT_COST).unwrap_or_default()
    })
    .clone()
}

fn google_client_id() -> Option<String> {
    std::env::var("GOOGLE_CLIENT_ID")
        .ok()
        .filter(|id| !id.trim().is_empty())
}

#[derive(Deserialize)]
pub struct GoogleRequest {
    pub credential: String,
}

#[derive(Deserialize)]
struct GoogleClaims {
    sub: String,
    email: String,
    #[serde(default)]
    email_verified: bool,
    name: Option<String>,
}

/// Sign in with a Google ID token issued for this server's client id.
pub async fn google(
    State(state): State<Arc<AppState>>,
    user: Option<axum::Extension<CurrentUser>>,
    headers: HeaderMap,
    Json(req): Json<GoogleRequest>,
) -> Result<Response, Failure> {
    use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};

    let client_id = google_client_id().ok_or_else(|| {
        fail(
            StatusCode::NOT_IMPLEMENTED,
            "Google sign-in is not set up. Set GOOGLE_CLIENT_ID.",
        )
    })?;
    let invalid = || {
        fail(
            StatusCode::UNAUTHORIZED,
            "Google did not vouch for this sign-in",
        )
    };
    let kid = decode_header(&req.credential)
        .ok()
        .and_then(|h| h.kid)
        .ok_or_else(invalid)?;
    let keys: JwkSet = async {
        reqwest::get("https://www.googleapis.com/oauth2/v3/certs")
            .await?
            .json()
            .await
    }
    .await
    .map_err(|e: reqwest::Error| {
        fail(
            StatusCode::BAD_GATEWAY,
            format!("Could not reach Google: {e}"),
        )
    })?;
    let key = keys
        .find(&kid)
        .and_then(|k| DecodingKey::from_jwk(k).ok())
        .ok_or_else(invalid)?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&[client_id]);
    validation.set_issuer(&["https://accounts.google.com", "accounts.google.com"]);
    let claims = decode::<GoogleClaims>(&req.credential, &key, &validation)
        .map_err(|_| invalid())?
        .claims;
    if !claims.email_verified {
        return Err(fail(
            StatusCode::UNAUTHORIZED,
            "This Google account's email is not verified",
        ));
    }
    let account = match find_by_email(&state.db_pool, &claims.email)
        .await
        .map_err(internal)?
    {
        Some(account) if account.is_active => account,
        Some(_) => return Err(fail(StatusCode::FORBIDDEN, "This account is disabled")),
        None => {
            if !may_register(&state.db_pool, user.as_ref().map(|u| &u.0))
                .await
                .map_err(internal)?
            {
                return Err(fail(
                    StatusCode::FORBIDDEN,
                    "An administrator must add this account first",
                ));
            }
            let name = claims.name.unwrap_or_else(|| claims.email.clone());
            insert_account(
                &state.db_pool,
                format!("google-{}", claims.sub),
                &claims.email,
                String::new(), // no password: cannot sign in with one
                name,
            )
            .await?
        }
    };
    sign_in(&state, &account, &headers, StatusCode::OK).await
}

#[derive(Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

/// Exchange a refresh token for a new access token.
pub async fn refresh(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RefreshRequest>,
) -> Result<Response, Failure> {
    let expired = || {
        fail(
            StatusCode::UNAUTHORIZED,
            "Session expired. Please sign in again.",
        )
    };
    let claims = EnterpriseAuthManager::new(get_jwt_secret())
        .validate_jwt(&req.refresh_token, "refresh")
        .map_err(|_| expired())?;
    let user = crate::middleware::auth::session_user(&state.db_pool, &claims)
        .await
        .ok_or_else(expired)?;
    let account = find_by_email(&state.db_pool, &user.email)
        .await
        .map_err(internal)?
        .ok_or_else(expired)?;
    let body = tokens(&account, &claims.sid).map_err(internal)?;
    Ok(Json(body).into_response())
}

/// What the sign-in page needs to know. Open to everyone.
pub async fn status(
    State(state): State<Arc<AppState>>,
    user: Option<axum::Extension<CurrentUser>>,
) -> Json<serde_json::Value> {
    let user = user.map(|u| u.0);
    let can_register = may_register(&state.db_pool, user.as_ref()).await;
    Json(json!({
        "login_required": login_required(),
        "can_register": can_register.unwrap_or(false),
        "google_client_id": google_client_id(),
        "user": user.map(|u| json!({
            "user_id": u.user_id, "email": u.email, "roles": u.roles,
            "local": u.user_id == LOCAL_USER,
        })),
    }))
}

pub async fn me(user: CurrentUser) -> Json<serde_json::Value> {
    Json(json!({ "user_id": user.user_id, "email": user.email, "roles": user.roles }))
}

pub async fn logout(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Result<Response, Failure> {
    if let Some(id) = &user.session_id {
        SessionManager::new(state.db_pool.clone())
            .revoke_session(id)
            .await
            .map_err(internal)?;
    }
    let event = AuditEvent::new(user.user_id, crate::audit::ACTION_LOGOUT.to_string());
    let _ = log_event(&state.db_pool, event).await;
    let cookie = format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0");
    let body = Json(json!({ "message": "Signed out" }));
    Ok(([(header::SET_COOKIE, cookie)], body).into_response())
}

pub async fn list_sessions(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, Failure> {
    let sessions = SessionManager::new(state.db_pool.clone())
        .get_user_sessions(&user.user_id)
        .await
        .map_err(internal)?;
    let sessions: Vec<_> = sessions
        .iter()
        .map(|s| {
            json!({
                "session_id": s.session_id, "created_at": s.created_at,
                "expires_at": s.expires_at, "user_agent": s.user_agent,
                "current": user.session_id.as_ref() == Some(&s.session_id),
            })
        })
        .collect();
    Ok(Json(json!(sessions)))
}

/// Sign out one of the user's own sessions.
pub async fn revoke_session(
    user: CurrentUser,
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
) -> Result<StatusCode, Failure> {
    let manager = SessionManager::new(state.db_pool.clone());
    let session = manager.get_session(&session_id).await.map_err(internal)?;
    if !session.is_some_and(|s| s.user_id == user.user_id) {
        return Err(fail(StatusCode::NOT_FOUND, "No such session"));
    }
    manager
        .revoke_session(&session_id)
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
