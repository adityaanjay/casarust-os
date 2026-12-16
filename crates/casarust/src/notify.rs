use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;

use crate::auth::{require_user, AppState, AuthedUser};
use crate::db::now_secs;
use crate::error::{ApiResult, AppError};

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

pub fn event_bus() -> tokio::sync::broadcast::Sender<Event> {
    tokio::sync::broadcast::channel(256).0
}

#[derive(Deserialize)]
pub struct CreateNotification {
    pub title: String,
    #[serde(default)]
    pub message: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default = "default_level")]
    pub level: String,
}

fn default_category() -> String {
    "system".to_string()
}
fn default_level() -> String {
    "info".to_string()
}

pub async fn create_notification(
    db: &crate::db::Db,
    n: &CreateNotification,
) -> Result<i64, sqlx::Error> {
    let now = now_secs();
    let res = sqlx::query(
        "INSERT INTO notifications (title, message, category, level, status, created_at) VALUES (?, ?, ?, ?, 'unread', ?)",
    )
    .bind(&n.title)
    .bind(&n.message)
    .bind(&n.category)
    .bind(&n.level)
    .bind(now)
    .execute(db)
    .await?;
    Ok(res.last_insert_rowid())
}

pub async fn notify_list(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<axum::Json<serde_json::Value>> {
    require_user(&user)?;
    let rows = sqlx::query("SELECT id, title, message, category, level, status, created_at FROM notifications ORDER BY created_at DESC LIMIT 200")
        .fetch_all(&state.db)
        .await
        .map_err(AppError::from)?;
    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "title": r.get::<String, _>("title"),
                "message": r.get::<String, _>("message"),
                "category": r.get::<String, _>("category"),
                "level": r.get::<String, _>("level"),
                "status": r.get::<String, _>("status"),
                "created_at": r.get::<i64, _>("created_at"),
            })
        })
        .collect();
    Ok(axum::Json(json!({ "success": true, "data": items })))
}

pub async fn notify_create(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<CreateNotification>,
) -> ApiResult<axum::Json<serde_json::Value>> {
    require_user(&user)?;
    if body.title.trim().is_empty() {
        return Err(AppError::bad_request("title is required"));
    }
    let id = create_notification(&state.db, &body)
        .await
        .map_err(AppError::from)?;
    let _ = state.event_tx.send(Event {
        kind: "notification".into(),
        message: body.title.clone(),
        data: None,
    });
    Ok(axum::Json(json!({ "success": true, "data": { "id": id } })))
}

pub async fn notify_mark_read(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(id): Path<i64>,
) -> ApiResult<axum::Json<serde_json::Value>> {
    require_user(&user)?;
    let res = sqlx::query("UPDATE notifications SET status = 'read' WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found("notification not found"));
    }
    Ok(axum::Json(json!({ "success": true })))
}

pub async fn notify_delete(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(id): Path<i64>,
) -> ApiResult<axum::Json<serde_json::Value>> {
    require_user(&user)?;
    let res = sqlx::query("DELETE FROM notifications WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found("notification not found"));
    }
    Ok(axum::Json(json!({ "success": true })))
}

/// Server-sent events stream from the internal event bus (replaces CasaOS MessageBus).
pub async fn notify_events(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<
    axum::response::Sse<
        impl tokio_stream::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>,
    >,
> {
    require_user(&user)?;
    use axum::response::sse::{Event, KeepAlive, Sse};
    use tokio_stream::wrappers::BroadcastStream;
    use tokio_stream::StreamExt;

    let stream = BroadcastStream::new(state.event_tx.subscribe()).filter_map(|item| match item {
        Ok(ev) => {
            let kind = ev.kind.clone();
            let data = serde_json::to_string(&ev).unwrap_or_default();
            Some(Ok(Event::default().event(kind).data(data)))
        }
        Err(_) => None,
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}
