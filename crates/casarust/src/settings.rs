use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use sqlx::Row;

use crate::auth::{require_user, AppState, AuthedUser};
use crate::db::{get_setting, set_setting};
use crate::error::{ApiResult, AppError};

pub async fn settings_get(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let rows = sqlx::query("SELECT key, value FROM settings")
        .fetch_all(&state.db)
        .await
        .map_err(AppError::from)?;
    let map: serde_json::Map<String, serde_json::Value> = rows
        .iter()
        .map(|r| {
            let k: String = r.get("key");
            let v: String = r.get("value");
            (k, serde_json::Value::String(v))
        })
        .collect();
    Ok(Json(json!({ "success": true, "data": map })))
}

#[derive(Deserialize)]
pub struct SettingsRequest {
    pub key: String,
    pub value: serde_json::Value,
}

pub async fn settings_set(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<SettingsRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    if body.key.is_empty() || body.key.len() > 128 {
        return Err(AppError::bad_request("key must be 1-128 characters"));
    }
    let value = match body.value {
        serde_json::Value::String(s) => s,
        other => other.to_string(),
    };
    set_setting(&state.db, &body.key, &value)
        .await
        .map_err(AppError::from)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn settings_get_one(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    axum::extract::Path(key): axum::extract::Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let value = get_setting(&state.db, &key).await;
    Ok(Json(json!({ "success": true, "data": value })))
}
