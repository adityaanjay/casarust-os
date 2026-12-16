use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use sqlx::Row;

use crate::auth::{require_admin, require_user, AppState, AuthedUser};
use crate::db::now_secs;
use crate::error::{ApiResult, AppError};

#[derive(Deserialize)]
pub struct UpdateUserRequest {
    pub nickname: Option<String>,
    pub email: Option<String>,
    pub description: Option<String>,
}

#[derive(Deserialize)]
pub struct ChangePasswordRequest {
    pub old_password: String,
    pub new_password: String,
}

fn user_json(r: &sqlx::sqlite::SqliteRow) -> serde_json::Value {
    json!({
        "id": r.get::<i64, _>("id"),
        "username": r.get::<String, _>("username"),
        "role": r.get::<String, _>("role"),
        "nickname": r.get::<String, _>("nickname"),
        "email": r.get::<String, _>("email"),
        "description": r.get::<String, _>("description"),
        "avatar": r.get::<String, _>("avatar"),
        "created_at": r.get::<i64, _>("created_at"),
        "updated_at": r.get::<i64, _>("updated_at"),
    })
}

pub async fn users_current(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    let row = sqlx::query("SELECT * FROM users WHERE id = ?")
        .bind(u.id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::not_found("user not found"))?;
    Ok(Json(json!({ "success": true, "data": user_json(&row) })))
}

pub async fn users_update_current(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<UpdateUserRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    let now = now_secs();
    sqlx::query(
        "UPDATE users SET
            nickname = CASE WHEN ? IS NULL THEN nickname ELSE ? END,
            email = CASE WHEN ? IS NULL THEN email ELSE ? END,
            description = CASE WHEN ? IS NULL THEN description ELSE ? END,
            updated_at = ?
         WHERE id = ?",
    )
    .bind(&body.nickname)
    .bind(body.nickname.clone().unwrap_or_default())
    .bind(&body.email)
    .bind(body.email.clone().unwrap_or_default())
    .bind(&body.description)
    .bind(body.description.clone().unwrap_or_default())
    .bind(now)
    .bind(u.id)
    .execute(&state.db)
    .await
    .map_err(AppError::from)?;
    users_current(State(state), user).await
}

pub async fn users_change_password(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<ChangePasswordRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    if body.new_password.len() < 5 {
        return Err(AppError::bad_request(
            "new password must be at least 5 characters",
        ));
    }
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(u.id)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::from)?;
    if !crate::auth::verify_password(&body.old_password, &hash) {
        return Err(AppError::unauthorized("old password incorrect"));
    }
    let new_hash = crate::auth::hash_password(&body.new_password)?;
    sqlx::query("UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?")
        .bind(&new_hash)
        .bind(now_secs())
        .bind(u.id)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    // invalidate all other sessions of this user
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(u.id)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn users_custom_get(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(key): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM user_settings WHERE user_id = ? AND key = ?")
            .bind(u.id)
            .bind(&key)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::from)?;
    Ok(Json(json!({ "success": true, "data": value })))
}

pub async fn users_custom_set(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(key): Path<String>,
    Json(value): Json<serde_json::Value>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    let value_str = match value {
        serde_json::Value::String(s) => s,
        other => other.to_string(),
    };
    sqlx::query("INSERT INTO user_settings (user_id, key, value) VALUES (?, ?, ?) ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value")
        .bind(u.id)
        .bind(&key)
        .bind(&value_str)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn users_custom_delete(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(key): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    sqlx::query("DELETE FROM user_settings WHERE user_id = ? AND key = ?")
        .bind(u.id)
        .bind(&key)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn users_list(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_admin(&user)?;
    let rows = sqlx::query("SELECT * FROM users ORDER BY id")
        .fetch_all(&state.db)
        .await
        .map_err(AppError::from)?;
    let items: Vec<serde_json::Value> = rows.iter().map(user_json).collect();
    Ok(Json(json!({ "success": true, "data": items })))
}

pub async fn users_create(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<Json<serde_json::Value>> {
    require_admin(&user)?;
    let username = body
        .get("username")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let password = body
        .get("password")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let role = body
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or("user")
        .to_string();
    if role != "admin" && role != "user" {
        return Err(AppError::bad_request("role must be 'admin' or 'user'"));
    }
    if username.is_empty() || username.len() > 64 {
        return Err(AppError::bad_request("username must be 1-64 characters"));
    }
    if password.len() < 5 {
        return Err(AppError::bad_request(
            "password must be at least 5 characters",
        ));
    }
    let hash = crate::auth::hash_password(&password)?;
    let now = now_secs();
    let res = sqlx::query(
        "INSERT INTO users (username, password_hash, role, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(username.trim())
    .bind(&hash)
    .bind(&role)
    .bind(now)
    .bind(now)
    .execute(&state.db)
    .await;
    if res.is_err() {
        return Err(AppError::conflict("username already exists"));
    }
    Ok(Json(json!({ "success": true })))
}

pub async fn users_delete(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_admin(&user)?;
    if id == u.id {
        return Err(AppError::bad_request("cannot delete your own account"));
    }
    let admin_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE role = 'admin'")
        .fetch_one(&state.db)
        .await
        .map_err(AppError::from)?;
    let target_role: Option<String> = sqlx::query_scalar("SELECT role FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::from)?;
    if target_role.as_deref() == Some("admin") && admin_count <= 1 {
        return Err(AppError::bad_request("cannot delete the last admin"));
    }
    let res = sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found("user not found"));
    }
    Ok(Json(json!({ "success": true })))
}
