use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use sqlx::Row;
use std::path::PathBuf;

use crate::auth::{audit_log, require_admin, require_user, AppState, AuthedUser};
use crate::db::now_secs;
use crate::error::{ApiResult, AppError};

fn app_store_dir(state: &AppState) -> PathBuf {
    state.config.db_path().join("appstore")
}

fn catalog_file(state: &AppState) -> PathBuf {
    app_store_dir(state).join("catalog.json")
}

#[derive(Deserialize)]
pub struct AppStoreQuery {
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub keyword: Option<String>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub page_size: Option<i64>,
}

fn row_to_store_app(r: &sqlx::sqlite::SqliteRow) -> serde_json::Value {
    let tags =
        serde_json::from_str::<serde_json::Value>(&r.get::<String, _>("tags")).unwrap_or(json!([]));
    let screenshots =
        serde_json::from_str::<serde_json::Value>(&r.get::<String, _>("screenshot_link"))
            .unwrap_or(json!([]));
    json!({
        "id": r.get::<i64, _>("id"),
        "title": r.get::<String, _>("title"),
        "description": r.get::<String, _>("description"),
        "tagline": r.get::<String, _>("tagline"),
        "icon": r.get::<String, _>("icon"),
        "category": r.get::<String, _>("category"),
        "category_id": r.get::<i64, _>("category_id"),
        "image": r.get::<String, _>("image"),
        "port_map": r.get::<String, _>("port_map"),
        "envs": r.get::<String, _>("envs"),
        "volumes": r.get::<String, _>("volumes"),
        "devices": r.get::<String, _>("devices"),
        "network_model": r.get::<String, _>("network_model"),
        "index": r.get::<String, _>("index_url"),
        "tip": r.get::<String, _>("tip"),
        "min_memory": r.get::<i64, _>("min_memory"),
        "min_disk": r.get::<i64, _>("min_disk"),
        "developer": r.get::<String, _>("developer"),
        "tags": tags,
        "screenshot_link": screenshots,
    })
}

pub async fn appstore_list(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Query(q): Query<AppStoreQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    if !catalog_file(&state).exists() {
        return Ok(Json(
            json!({ "success": true, "data": { "items": [], "total": 0, "note": "catalog empty; call /api/v1/web/sync/appstore" } }),
        ));
    }
    let rows = sqlx::query("SELECT * FROM app_store_apps ORDER BY id")
        .fetch_all(&state.db)
        .await
        .map_err(AppError::from)?;
    let keyword = q.keyword.clone().unwrap_or_default().to_lowercase();
    let mut items: Vec<serde_json::Value> = rows
        .iter()
        .filter(|r| {
            q.category
                .as_ref()
                .map(|c| r.get::<String, _>("category") == *c)
                .unwrap_or(true)
        })
        .filter(|r| {
            if keyword.is_empty() {
                true
            } else {
                r.get::<String, _>("title")
                    .to_lowercase()
                    .contains(&keyword)
                    || r.get::<String, _>("description")
                        .to_lowercase()
                        .contains(&keyword)
                    || r.get::<String, _>("tagline")
                        .to_lowercase()
                        .contains(&keyword)
            }
        })
        .map(row_to_store_app)
        .collect();
    let total = items.len();
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(20).clamp(1, 100) as usize;
    let start = ((page - 1) as usize) * page_size;
    let items = if start < items.len() {
        items.drain(start..).take(page_size).collect()
    } else {
        vec![]
    };
    Ok(Json(
        json!({ "success": true, "data": { "items": items, "total": total, "page": page, "page_size": page_size } }),
    ))
}

pub async fn appstore_categories(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let rows = sqlx::query("SELECT DISTINCT category FROM app_store_apps ORDER BY category")
        .fetch_all(&state.db)
        .await
        .map_err(AppError::from)?;
    let categories: Vec<String> = rows
        .iter()
        .map(|r| r.get::<String, _>(0))
        .filter(|c| !c.is_empty())
        .collect();
    Ok(Json(json!({ "success": true, "data": categories })))
}

pub async fn appstore_get(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let row = sqlx::query("SELECT * FROM app_store_apps WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::not_found("app not found in store"))?;
    Ok(Json(
        json!({ "success": true, "data": row_to_store_app(&row) }),
    ))
}

/// Sync the store catalog. Sources, in order: configured remote URL (CasaOS
/// appstore-compatible JSON), else bundled seed catalog.
pub async fn appstore_sync(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_admin(&user)?;
    let _ = std::fs::create_dir_all(app_store_dir(&state));
    let catalog_json: String = if let Some(url) = state
        .config
        .app
        .appstore_url
        .as_deref()
        .filter(|u| !u.is_empty())
    {
        let body = tokio::process::Command::new("curl")
            .args(["-fsSL", "--max-time", "30", url])
            .output()
            .await
            .map_err(|e| AppError::internal(format!("sync failed: {e}")))?;
        if !body.status.success() {
            return Err(AppError::internal(format!(
                "catalog download failed with status {}",
                body.status
            )));
        }
        let text = String::from_utf8_lossy(&body.stdout).into_owned();
        std::fs::write(catalog_file(&state), &text).map_err(AppError::from)?;
        text
    } else {
        let seed = include_str!("../assets/seed_catalog.json").to_string();
        std::fs::write(catalog_file(&state), &seed).map_err(AppError::from)?;
        seed
    };
    let imported = import_catalog(&state, &catalog_json).await?;
    Ok(Json(
        json!({ "success": true, "data": { "imported": imported } }),
    ))
}

pub async fn import_catalog(state: &AppState, catalog_json: &str) -> Result<usize, AppError> {
    let v: serde_json::Value = serde_json::from_str(catalog_json)
        .map_err(|e| AppError::bad_request(format!("invalid catalog json: {e}")))?;
    let list = v
        .get("list")
        .and_then(|l| l.as_array())
        .cloned()
        .or_else(|| v.as_array().cloned())
        .ok_or_else(|| {
            AppError::bad_request("catalog must be an object with a 'list' array or an array")
        })?;
    let now = now_secs();
    let mut count = 0;
    for item in &list {
        let id = item.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        if id == 0 {
            continue;
        }
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        sqlx::query(
            "INSERT OR REPLACE INTO app_store_apps
             (id, title, description, tagline, icon, category, category_id, image, port_map, envs, volumes,
              devices, network_model, index_url, tip, min_memory, min_disk, developer, tags, screenshot_link, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(&title)
        .bind(item.get("description").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("tagline").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("icon").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("category").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("category_id").and_then(|v| v.as_i64()).unwrap_or(0))
        .bind(item.get("image").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("port_map").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("envs").map(|e| e.to_string()).unwrap_or_else(|| "[]".into()))
        .bind(item.get("volumes").map(|e| e.to_string()).unwrap_or_else(|| "[]".into()))
        .bind(item.get("devices").map(|e| e.to_string()).unwrap_or_else(|| "[]".into()))
        .bind(item.get("network_model").and_then(|v| v.as_str()).unwrap_or("bridge"))
        .bind(item.get("index").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("tip").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("min_memory").and_then(|v| v.as_i64()).unwrap_or(0))
        .bind(item.get("min_disk").and_then(|v| v.as_i64()).unwrap_or(0))
        .bind(item.get("developer").and_then(|v| v.as_str()).unwrap_or(""))
        .bind(item.get("tags").map(|e| e.to_string()).unwrap_or_else(|| "[]".into()))
        .bind(item.get("screenshot_link").map(|e| e.to_string()).unwrap_or_else(|| "[]".into()))
        .bind(now)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
        count += 1;
    }
    Ok(count)
}

// ---------------------------------------------------------------------------
// Installed apps
// ---------------------------------------------------------------------------

fn app_row(r: &sqlx::sqlite::SqliteRow) -> serde_json::Value {
    json!({
        "id": r.get::<i64, _>("id"),
        "name": r.get::<String, _>("name"),
        "image": r.get::<String, _>("image"),
        "store_id": r.get::<Option<i64>, _>("store_id"),
        "port": r.get::<String, _>("port"),
        "index_url": r.get::<String, _>("index_url"),
        "volumes": r.get::<String, _>("volumes"),
        "envs": r.get::<String, _>("envs"),
        "status": r.get::<String, _>("status"),
        "container_id": r.get::<String, _>("container_id"),
        "compose_dir": r.get::<String, _>("compose_dir"),
        "created_at": r.get::<i64, _>("created_at"),
        "updated_at": r.get::<i64, _>("updated_at"),
    })
}

pub async fn apps_list(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let rows = sqlx::query("SELECT * FROM apps ORDER BY id")
        .fetch_all(&state.db)
        .await
        .map_err(AppError::from)?;
    let items: Vec<serde_json::Value> = rows.iter().map(app_row).collect();
    Ok(Json(json!({ "success": true, "data": items })))
}

#[derive(Deserialize)]
pub struct InstallRequest {
    pub store_id: Option<i64>,
    pub name: Option<String>,
    pub image: Option<String>,
    pub port: Option<String>,
    pub index_url: Option<String>,
    pub volumes: Option<Vec<String>>,
    pub envs: Option<Vec<String>>,
}

pub fn parse_ports(port_map: &str) -> Vec<(u16, u16)> {
    // CasaOS port_map format: "8088:80" or comma-separated "8088:80,9090:90"
    let mut out = Vec::new();
    for part in port_map.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let mut it = part.split(':');
        let host = it.next().and_then(|s| s.trim().parse().ok());
        let container = match it.next() {
            Some(c) => c.trim().parse().ok(),
            None => host,
        };
        if let (Some(h), Some(c)) = (host, container) {
            out.push((h, c));
        }
    }
    out
}

fn parse_pairs(list: &[String]) -> Vec<(String, String)> {
    list.iter()
        .filter_map(|s| {
            let mut it = s.splitn(2, ':');
            let k = it.next()?.trim();
            let v = it.next().unwrap_or("").trim();
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

fn parse_volume_binds(list: &[String], state: &AppState) -> Vec<(String, String)> {
    list.iter()
        .filter_map(|s| {
            let mut it = s.splitn(2, ':');
            let host = it.next()?.trim();
            let container = it.next().unwrap_or("").trim();
            if container.is_empty() {
                return None;
            }
            let host_path = if PathBuf::from(host).is_absolute() {
                PathBuf::from(host)
            } else {
                state.config.data_path().join(host)
            };
            Some((
                host_path.to_string_lossy().into_owned(),
                container.to_string(),
            ))
        })
        .collect()
}

pub async fn apps_install(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<InstallRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    let client = state
        .docker
        .as_ref()
        .ok_or_else(|| AppError::service_unavailable("docker is not available on this host"))?;

    let (name, image, port_map, index_url, volumes, envs, store_id) = if let Some(sid) =
        body.store_id
    {
        let row = sqlx::query("SELECT * FROM app_store_apps WHERE id = ?")
            .bind(sid)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::from)?
            .ok_or_else(|| AppError::not_found("store app not found"))?;
        (
            body.name
                .clone()
                .unwrap_or_else(|| row.get::<String, _>("title")),
            row.get::<String, _>("image"),
            row.get::<String, _>("port_map"),
            row.get::<String, _>("index_url"),
            serde_json::from_str::<Vec<String>>(&row.get::<String, _>("volumes"))
                .unwrap_or_default(),
            serde_json::from_str::<Vec<String>>(&row.get::<String, _>("envs")).unwrap_or_default(),
            Some(sid),
        )
    } else {
        (
            body.name
                .clone()
                .ok_or_else(|| AppError::bad_request("name required"))?,
            body.image
                .clone()
                .ok_or_else(|| AppError::bad_request("image required"))?,
            body.port.clone().unwrap_or_default(),
            body.index_url.clone().unwrap_or_default(),
            body.volumes.clone().unwrap_or_default(),
            body.envs.clone().unwrap_or_default(),
            None,
        )
    };

    let name = sanitize_name(&name)?;
    let ports = parse_ports(&port_map);
    if let Some((h, _)) = ports.first() {
        let in_use = crate::sysmon_net::listening_ports()
            .iter()
            .any(|p| p.get("port").and_then(|v| v.as_u64()) == Some(*h as u64));
        if in_use {
            return Err(AppError::conflict(format!("host port {h} already in use")));
        }
    }

    // write compose project files
    let compose_dir = state.config.data_path().join("apps").join(&name);
    tokio::fs::create_dir_all(&compose_dir)
        .await
        .map_err(AppError::from)?;
    let compose = render_compose(&name, &image, &ports, &volumes, &envs, &index_url);
    tokio::fs::write(compose_dir.join("docker-compose.yml"), compose)
        .await
        .map_err(AppError::from)?;

    // pull image, create container, start
    client
        .image_pull(&image)
        .await
        .map_err(AppError::internal)?;
    let volume_binds = parse_volume_binds(&volumes, &state);
    let env_pairs = parse_pairs(&envs);
    let container_id = client
        .create_container(&name, &image, &ports, &volume_binds, &env_pairs)
        .await
        .map_err(AppError::internal)?;
    client
        .container_start(&container_id)
        .await
        .map_err(AppError::internal)?;

    let now = now_secs();
    let res = sqlx::query(
        "INSERT INTO apps (name, image, store_id, port, index_url, volumes, envs, status, compose_dir, container_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, 'running', ?, ?, ?, ?)",
    )
    .bind(&name)
    .bind(&image)
    .bind(store_id)
    .bind(&port_map)
    .bind(&index_url)
    .bind(serde_json::to_string(&volumes).unwrap_or_default())
    .bind(serde_json::to_string(&envs).unwrap_or_default())
    .bind(compose_dir.to_string_lossy().to_string())
    .bind(&container_id)
    .bind(now)
    .bind(now)
    .execute(&state.db)
    .await;
    if res.is_err() {
        let _ = client.container_remove(&container_id, true).await;
        return Err(AppError::conflict("app with this name already exists"));
    }
    let id: i64 = sqlx::query_scalar("SELECT id FROM apps WHERE name = ?")
        .bind(&name)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::from)?;
    audit_log(&state.db, Some(u.id), &u.username, "app_install", &name, "").await;
    let _ = state.event_tx.send(crate::notify::Event {
        kind: "app".into(),
        message: format!("app {name} installed"),
        data: None,
    });
    Ok(Json(
        json!({ "success": true, "data": { "id": id, "name": name, "container_id": container_id } }),
    ))
}

fn sanitize_name(name: &str) -> Result<String, AppError> {
    let cleaned: String = name
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if cleaned.is_empty() || cleaned != name.trim() && name.trim().is_empty() {
        return Err(AppError::bad_request("invalid app name"));
    }
    if cleaned.is_empty() {
        return Err(AppError::bad_request("invalid app name"));
    }
    Ok(cleaned.to_lowercase())
}

fn render_compose(
    name: &str,
    image: &str,
    ports: &[(u16, u16)],
    volumes: &[String],
    envs: &[String],
    index_url: &str,
) -> String {
    let mut s = format!("services:\n  {name}:\n    image: {image}\n    restart: unless-stopped\n");
    if !ports.is_empty() {
        s.push_str("    ports:\n");
        for (h, c) in ports {
            s.push_str(&format!("      - \"{h}:{c}\"\n"));
        }
    }
    if !volumes.is_empty() {
        s.push_str("    volumes:\n");
        for v in volumes {
            s.push_str(&format!("      - \"{v}\"\n"));
        }
    }
    if !envs.is_empty() {
        s.push_str("    environment:\n");
        for e in envs {
            s.push_str(&format!("      - \"{e}\"\n"));
        }
    }
    if !index_url.is_empty() {
        s.push_str(&format!("    # index: {index_url}\n"));
    }
    s
}

pub async fn apps_get(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let row = sqlx::query("SELECT * FROM apps WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::not_found("app not found"))?;
    let mut app = app_row(&row);
    let container_id = row.get::<String, _>("container_id");
    if let (Some(client), true) = (&state.docker, !container_id.is_empty()) {
        if let Ok(list) = client.containers(true).await {
            if let Some(c) = list.as_array().and_then(|a| {
                a.iter()
                    .find(|c| c.get("Id").and_then(|v| v.as_str()) == Some(container_id.as_str()))
            }) {
                app["state"] = c.get("State").cloned().unwrap_or(json!("unknown"));
                app["status_text"] = c.get("Status").cloned().unwrap_or(json!(""));
            }
        }
    }
    Ok(Json(json!({ "success": true, "data": app })))
}

pub async fn apps_action(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path((id, action)): Path<(i64, String)>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    let client = state
        .docker
        .as_ref()
        .ok_or_else(|| AppError::service_unavailable("docker is not available on this host"))?;
    let container_id: String = sqlx::query_scalar("SELECT container_id FROM apps WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::from)?
        .filter(|s: &String| !s.is_empty())
        .ok_or_else(|| AppError::not_found("app not found"))?;
    let new_status = match action.as_str() {
        "start" => {
            client
                .container_start(&container_id)
                .await
                .map_err(AppError::internal)?;
            "running"
        }
        "stop" => {
            client
                .container_stop(&container_id)
                .await
                .map_err(AppError::internal)?;
            "stopped"
        }
        "restart" => {
            client
                .container_restart(&container_id)
                .await
                .map_err(AppError::internal)?;
            "running"
        }
        _ => {
            return Err(AppError::bad_request(
                "action must be start, stop or restart",
            ))
        }
    };
    sqlx::query("UPDATE apps SET status = ?, updated_at = ? WHERE id = ?")
        .bind(new_status)
        .bind(now_secs())
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    audit_log(
        &state.db,
        Some(u.id),
        &u.username,
        &format!("app_{action}"),
        &container_id,
        "",
    )
    .await;
    Ok(Json(json!({ "success": true })))
}

pub async fn apps_uninstall(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_user(&user)?;
    let client = state
        .docker
        .as_ref()
        .ok_or_else(|| AppError::service_unavailable("docker is not available on this host"))?;
    let row = sqlx::query("SELECT name, container_id, compose_dir FROM apps WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::not_found("app not found"))?;
    let container_id: String = row.get("container_id");
    if !container_id.is_empty() {
        let _ = client.container_remove(&container_id, true).await;
    }
    let compose_dir: String = row.get("compose_dir");
    if !compose_dir.is_empty() {
        let dir = PathBuf::from(&compose_dir);
        if dir.starts_with(state.config.data_path().join("apps")) {
            let _ = tokio::fs::remove_dir_all(dir).await;
        }
    }
    sqlx::query("DELETE FROM apps WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    audit_log(
        &state.db,
        Some(u.id),
        &u.username,
        "app_uninstall",
        row.get::<String, _>("name").as_str(),
        "",
    )
    .await;
    Ok(Json(json!({ "success": true })))
}

pub async fn apps_logs(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(id): Path<i64>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let client = state
        .docker
        .as_ref()
        .ok_or_else(|| AppError::service_unavailable("docker is not available on this host"))?;
    let container_id: String = sqlx::query_scalar("SELECT container_id FROM apps WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::from)?
        .filter(|s: &String| !s.is_empty())
        .ok_or_else(|| AppError::not_found("app not found"))?;
    let tail: u32 = q
        .get("tail")
        .and_then(|t| t.parse().ok())
        .unwrap_or(200)
        .min(2000);
    let logs = client
        .container_logs(&container_id, tail)
        .await
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "success": true, "data": logs })))
}
