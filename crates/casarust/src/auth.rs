use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use axum::{extract::Request, Json};
use rand::RngCore;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::db::{now_secs, Db};
use crate::error::{ApiResult, AppError};

pub const SESSION_COOKIE: &str = "casarust_session";

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub session_ttl: Duration,
    pub limiter: Arc<RateLimiter>,
    pub event_tx: tokio::sync::broadcast::Sender<crate::notify::Event>,
    pub config: Arc<crate::config::AppConfig>,
    pub docker: Option<Arc<crate::docker::DockerClient>>,
    pub tasks: Arc<crate::files::TaskMap>,
}

#[derive(Clone)]
pub struct AuthedUser {
    pub id: i64,
    pub username: String,
    pub role: String,
}

pub fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::internal(format!("password hashing failed: {e}")))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
        .unwrap_or(false)
}

pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn sha256_hex(data: &str) -> String {
    let mut h = Sha256::new();
    h.update(data.as_bytes());
    hex::encode(h.finalize())
}

pub struct RateLimiter {
    max: u32,
    window: Duration,
    buckets: tokio::sync::Mutex<HashMap<IpAddr, Vec<Instant>>>,
}

impl RateLimiter {
    pub fn new(max: u32, window: Duration) -> Self {
        Self {
            max,
            window,
            buckets: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    pub async fn check(&self, ip: IpAddr) -> bool {
        let mut buckets = self.buckets.lock().await;
        let now = Instant::now();
        let hits = buckets.entry(ip).or_default();
        hits.retain(|t| now.duration_since(*t) < self.window);
        if hits.len() >= self.max as usize {
            return false;
        }
        hits.push(now);
        if buckets.len() > 10_000 {
            buckets.retain(|_, v| !v.is_empty());
        }
        true
    }
}

fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(|s| s.trim().to_string())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

pub async fn audit_log(
    db: &Db,
    user_id: Option<i64>,
    username: &str,
    action: &str,
    target: &str,
    ip: &str,
) {
    let _ = sqlx::query("INSERT INTO audit_log (user_id, username, action, target, ip, created_at) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(user_id)
        .bind(username)
        .bind(action)
        .bind(target)
        .bind(ip)
        .bind(now_secs())
        .execute(db)
        .await;
}

/// Middleware: authentication + CSRF + auth-endpoint rate limiting.
pub async fn auth_middleware(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    let path = request.uri().path().to_string();
    let method = request.method().clone();
    let headers = request.headers().clone();

    let is_auth_endpoint = path == "/api/v1/users/login"
        || path == "/api/v1/users/register"
        || path == "/api/v1/users/status";
    if is_auth_endpoint {
        let ip = client_ip(&headers);
        let ip: IpAddr = ip.parse().unwrap_or(IpAddr::from([127, 0, 0, 1]));
        if !state.limiter.check(ip).await {
            return Err(AppError {
                status: axum::http::StatusCode::TOO_MANY_REQUESTS,
                message: "too many requests, slow down".into(),
            });
        }
    }

    let unsafe_method = method == axum::http::Method::POST
        || method == axum::http::Method::PUT
        || method == axum::http::Method::DELETE
        || method == axum::http::Method::PATCH;
    let cookie_present = headers.get(axum::http::header::COOKIE).is_some();

    let user = match resolve_user(&state, &headers, &method, &path).await {
        Ok(u) => Some(u),
        Err(e) => {
            // For unsafe cookie-authenticated requests, surface CSRF failures as 403
            if unsafe_method && cookie_present && !is_auth_endpoint {
                return Err(e);
            }
            None
        }
    };

    let is_public = path == "/api/health"
        || path == "/"
        || path.starts_with("/assets")
        || path == "/index.html"
        || is_auth_endpoint;
    if !is_public && user.is_none() {
        return Err(AppError::unauthorized("authentication required"));
    }

    let mut request = request;
    request.extensions_mut().insert(user);
    Ok(next.run(request).await)
}

async fn resolve_user(
    state: &AppState,
    headers: &HeaderMap,
    method: &axum::http::Method,
    _path: &str,
) -> Result<AuthedUser, AppError> {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string());
    let cookie_token = headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';').find_map(|pair| {
                let mut it = pair.trim().splitn(2, '=');
                let k = it.next()?.trim();
                if k == SESSION_COOKIE {
                    it.next().map(|v| v.trim().to_string())
                } else {
                    None
                }
            })
        });

    let token = match (bearer, cookie_token) {
        (Some(b), _) => (b, false),
        (None, Some(c)) => (c, true),
        (None, None) => return Err(AppError::unauthorized("no credentials")),
    };

    let token_hash = sha256_hex(&token.0);
    let row = sqlx::query(
        "SELECT s.user_id, s.csrf_token, s.expires_at, u.username, u.role
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ?",
    )
    .bind(&token_hash)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| AppError::internal(format!("db: {e}")))?
    .ok_or_else(|| AppError::unauthorized("invalid session"))?;

    let expires_at: i64 = row.get("expires_at");
    if expires_at < now_secs() {
        return Err(AppError::unauthorized("session expired"));
    }
    let via_cookie = token.1;
    if via_cookie && unsafe_needs_csrf(method) {
        let header_token = headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let csrf: String = row.get("csrf_token");
        if header_token != csrf {
            return Err(AppError::forbidden("CSRF token missing or invalid"));
        }
    }
    Ok(AuthedUser {
        id: row.get("user_id"),
        username: row.get("username"),
        role: row.get("role"),
    })
}

fn unsafe_needs_csrf(method: &axum::http::Method) -> bool {
    method == axum::http::Method::POST
        || method == axum::http::Method::PUT
        || method == axum::http::Method::DELETE
        || method == axum::http::Method::PATCH
}

pub fn require_admin(user: &Option<AuthedUser>) -> Result<&AuthedUser, AppError> {
    let u = user
        .as_ref()
        .ok_or_else(|| AppError::unauthorized("authentication required"))?;
    if u.role != "admin" {
        return Err(AppError::forbidden("admin role required"));
    }
    Ok(u)
}

pub fn require_user(user: &Option<AuthedUser>) -> Result<&AuthedUser, AppError> {
    user.as_ref()
        .ok_or_else(|| AppError::unauthorized("authentication required"))
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(serde::Serialize)]
pub struct SessionInfo {
    pub token: String,
    pub csrf_token: String,
    pub expires_at: i64,
}

pub async fn users_status(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await
        .map_err(AppError::from)?;
    Ok(Json(
        json!({ "success": true, "data": { "initialized": count > 0 } }),
    ))
}

pub async fn users_register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await
        .map_err(AppError::from)?;
    if count > 0 {
        return Err(AppError::forbidden(
            "initial user already created; sign in to add users",
        ));
    }
    let session = create_user_and_login(&state, &body, "admin").await?;
    audit_log(
        &state.db,
        None,
        &body.username,
        "register",
        "first admin created",
        &client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "success": true, "data": session })))
}

pub async fn create_user_and_login(
    state: &AppState,
    body: &LoginRequest,
    role: &str,
) -> Result<SessionInfo, AppError> {
    let username = body.username.trim();
    if username.is_empty() || username.len() > 64 {
        return Err(AppError::bad_request("username must be 1-64 characters"));
    }
    if body.password.len() < 5 {
        return Err(AppError::bad_request(
            "password must be at least 5 characters",
        ));
    }
    let hash = hash_password(&body.password)?;
    let now = now_secs();
    let result = sqlx::query(
        "INSERT INTO users (username, password_hash, role, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(username)
    .bind(&hash)
    .bind(role)
    .bind(now)
    .bind(now)
    .execute(&state.db)
    .await;
    if result.is_err() {
        return Err(AppError::conflict("username already exists"));
    }
    let user_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE username = ?")
        .bind(username)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::from)?;
    issue_session(state, user_id).await
}

pub async fn issue_session(state: &AppState, user_id: i64) -> Result<SessionInfo, AppError> {
    let token = random_token();
    let csrf = random_token();
    let now = now_secs();
    let expires_at = now + state.session_ttl.as_secs() as i64;
    sqlx::query("INSERT INTO sessions (user_id, token_hash, csrf_token, expires_at, created_at) VALUES (?, ?, ?, ?, ?)")
        .bind(user_id)
        .bind(sha256_hex(&token))
        .bind(&csrf)
        .bind(expires_at)
        .bind(now)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    // opportunistic cleanup of expired sessions
    let _ = sqlx::query("DELETE FROM sessions WHERE expires_at < ?")
        .bind(now)
        .execute(&state.db)
        .await;
    Ok(SessionInfo {
        token,
        csrf_token: csrf,
        expires_at,
    })
}

pub async fn users_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let row = sqlx::query("SELECT id, password_hash FROM users WHERE username = ?")
        .bind(body.username.trim())
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::from)?;
    let (user_id, hash) = match row {
        Some(r) => (r.get::<i64, _>("id"), r.get::<String, _>("password_hash")),
        None => {
            // constant-ish time: verify against a dummy hash
            let _ = verify_password(&body.password, DUMMY_HASH);
            return Err(AppError::unauthorized("invalid username or password"));
        }
    };
    if !verify_password(&body.password, &hash) {
        audit_log(
            &state.db,
            Some(user_id),
            &body.username,
            "login_failed",
            "",
            &client_ip(&headers),
        )
        .await;
        return Err(AppError::unauthorized("invalid username or password"));
    }
    let session = issue_session(&state, user_id).await?;
    audit_log(
        &state.db,
        Some(user_id),
        &body.username,
        "login",
        "",
        &client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "success": true, "data": session })))
}

pub async fn users_logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string());
    if let Some(t) = token {
        let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(sha256_hex(&t))
            .execute(&state.db)
            .await;
    }
    Ok(Json(json!({ "success": true })))
}

const DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$YWFhYWFhYWFhYWFhYWFhYQ$LfcV3TWWvHj4MnpLzlqnJcJ4PFvc0VAXWpVGpUhNoV4";
