use axum::extract::{Path, State};
use axum::Json;
use serde_json::json;

use crate::auth::{require_admin, require_user, AppState, AuthedUser};
use crate::docker::DockerClient;
use crate::error::{ApiResult, AppError};

fn docker(state: &AppState) -> Result<std::sync::Arc<DockerClient>, AppError> {
    state
        .docker
        .clone()
        .ok_or_else(|| AppError::service_unavailable("docker is not available on this host"))
}

fn simplify_containers(v: &serde_json::Value) -> Vec<serde_json::Value> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .map(|c| {
                    let mut names = Vec::new();
                    if let Some(n) = c.get("Names").and_then(|n| n.as_array()) {
                        names = n
                            .iter()
                            .filter_map(|x| x.as_str())
                            .map(|s| s.trim_start_matches('/').to_string())
                            .collect();
                    }
                    json!({
                        "id": c.get("Id").and_then(|v| v.as_str()).unwrap_or(""),
                        "name": names.first().cloned().unwrap_or_default(),
                        "image": c.get("Image").and_then(|v| v.as_str()).unwrap_or(""),
                        "state": c.get("State").and_then(|v| v.as_str()).unwrap_or(""),
                        "status": c.get("Status").and_then(|v| v.as_str()).unwrap_or(""),
                        "created": c.get("Created").and_then(|v| v.as_i64()).unwrap_or(0),
                        "ports": c.get("Ports").cloned().unwrap_or(serde_json::Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub async fn docker_version(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let version = docker(&state)?
        .version()
        .await
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "success": true, "data": version })))
}

pub async fn docker_info(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let info = docker(&state)?.info().await.map_err(AppError::internal)?;
    Ok(Json(json!({ "success": true, "data": {
        "containers": info.get("Containers").cloned().unwrap_or(json!(0)),
        "containers_running": info.get("ContainersRunning").cloned().unwrap_or(json!(0)),
        "images": info.get("Images").cloned().unwrap_or(json!(0)),
        "version": info.get("ServerVersion").cloned().unwrap_or(json!("")),
        "operating_system": info.get("OperatingSystem").cloned().unwrap_or(json!("")),
        "mem_total": info.get("MemTotal").cloned().unwrap_or(json!(0)),
        "ncpu": info.get("NCPU").cloned().unwrap_or(json!(0)),
    } })))
}

pub async fn docker_containers(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let list = docker(&state)?
        .containers(true)
        .await
        .map_err(AppError::internal)?;
    Ok(Json(
        json!({ "success": true, "data": simplify_containers(&list) }),
    ))
}

pub async fn docker_images(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let list = docker(&state)?.images().await.map_err(AppError::internal)?;
    let items: Vec<serde_json::Value> = list
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|i| {
                    json!({
                        "id": i.get("Id").and_then(|v| v.as_str()).unwrap_or(""),
                        "tags": i.get("RepoTags").cloned().unwrap_or(json!([])),
                        "size": i.get("Size").and_then(|v| v.as_i64()).unwrap_or(0),
                        "created": i.get("Created").and_then(|v| v.as_i64()).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Json(json!({ "success": true, "data": items })))
}

pub async fn docker_container_action(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path((id, action)): Path<(String, String)>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_admin(&user)?;
    let client = docker(&state)?;
    let result = match action.as_str() {
        "start" => client.container_start(&id).await,
        "stop" => client.container_stop(&id).await,
        "restart" => client.container_restart(&id).await,
        "remove" => client.container_remove(&id, true).await,
        _ => {
            return Err(AppError::bad_request(
                "action must be start, stop, restart or remove",
            ))
        }
    };
    if let Err(e) = result {
        return Err(AppError::internal(e));
    }
    crate::auth::audit_log(
        &state.db,
        Some(u.id),
        &u.username,
        &format!("docker_{action}"),
        &id,
        "",
    )
    .await;
    Ok(Json(json!({ "success": true })))
}

pub async fn docker_container_logs(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(id): Path<String>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let tail: u32 = q
        .get("tail")
        .and_then(|t| t.parse().ok())
        .unwrap_or(200)
        .min(2000);
    let logs = docker(&state)?
        .container_logs(&id, tail)
        .await
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "success": true, "data": logs })))
}
