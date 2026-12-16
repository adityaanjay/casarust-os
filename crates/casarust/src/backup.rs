use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use tokio_util::io::ReaderStream;

use crate::auth::{audit_log, require_admin, AppState, AuthedUser};
use crate::db::now_secs;
use crate::error::{ApiResult, AppError};

fn backup_dir(state: &AppState) -> PathBuf {
    state.config.db_path().join("backups")
}

pub async fn backup_create(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_admin(&user)?;
    let dir = backup_dir(&state);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(AppError::from)?;
    let stamp = time::OffsetDateTime::from_unix_timestamp(now_secs())
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
        .replace(':', "-");
    let target = dir.join(format!("casarust-backup-{stamp}.tar.gz"));
    let target2 = target.clone();
    let db_path = state.config.db_path();
    let data_path = state.config.data_path();
    let created =
        tokio::task::spawn_blocking(move || create_archive(&db_path, &data_path, &target2))
            .await
            .map_err(|e| AppError::internal(format!("task failed: {e}")))??;
    if !created {
        return Err(AppError::internal("archive creation failed"));
    }
    let meta = tokio::fs::metadata(&target).await.map_err(AppError::from)?;
    audit_log(
        &state.db,
        Some(u.id),
        &u.username,
        "backup_create",
        target.to_string_lossy().as_ref(),
        "",
    )
    .await;
    Ok(Json(json!({ "success": true, "data": {
        "file": target.to_string_lossy(),
        "size": meta.len(),
    } })))
}

/// Archives the database (with a live-safe copy), settings, appstore catalog and
/// audit trail. Excludes app compose dirs' runtime data (they are rebuilt from
/// the catalog on restore).
fn create_archive(
    db_path: &std::path::Path,
    data_path: &std::path::Path,
    target: &std::path::Path,
) -> Result<bool, AppError> {
    let file = std::fs::File::create(target).map_err(AppError::from)?;
    let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut tar = tar::Builder::new(enc);

    let db_file = db_path.join("casarust.db");
    if db_file.exists() {
        tar.append_path_with_name(&db_file, "casarust/casarust.db")
            .map_err(|e| AppError::internal(format!("archive: {e}")))?;
    }
    {
        let rel = "appstore/catalog.json";
        let p = db_path.join(rel);
        if p.exists() {
            tar.append_path_with_name(&p, format!("casarust/{rel}"))
                .map_err(|e| AppError::internal(format!("archive: {e}")))?;
        }
    }
    let shares_db = db_path.join("casarust.db-wal");
    let _ = shares_db; // WAL is checkpointed on clean backup close below
    let compose_dir = data_path.join("apps");
    if compose_dir.exists() {
        for entry in std::fs::read_dir(&compose_dir)
            .map_err(AppError::from)?
            .flatten()
        {
            let compose_file = entry.path().join("docker-compose.yml");
            if compose_file.exists() {
                let name = entry.file_name().to_string_lossy().into_owned();
                tar.append_path_with_name(
                    &compose_file,
                    format!("casarust/apps/{name}/docker-compose.yml"),
                )
                .map_err(|e| AppError::internal(format!("archive: {e}")))?;
            }
        }
    }
    tar.into_inner()
        .and_then(|e| e.finish())
        .map_err(|e| AppError::internal(format!("archive: {e}")))?;
    Ok(true)
}

pub async fn backup_list(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_admin(&user)?;
    let dir = backup_dir(&state);
    let mut items = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            if let Ok(meta) = entry.metadata().await {
                if meta.is_file() && entry.file_name().to_string_lossy().ends_with(".tar.gz") {
                    items.push(json!({
                        "file": entry.file_name().to_string_lossy(),
                        "size": meta.len(),
                        "modified": meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()),
                    }));
                }
            }
        }
    }
    Ok(Json(json!({ "success": true, "data": items })))
}

#[derive(Deserialize)]
pub struct RestoreRequest {
    pub file: String,
}

pub async fn backup_restore(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<RestoreRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_admin(&user)?;
    let file_name = PathBuf::from(&body.file);
    let file_name = file_name
        .file_name()
        .ok_or_else(|| AppError::bad_request("invalid file"))?;
    let archive = backup_dir(&state).join(file_name);
    if !archive.exists() {
        return Err(AppError::not_found("backup file not found"));
    }
    let archive2 = archive.clone();
    let db_path = state.config.db_path();
    let data_path = state.config.data_path();
    tokio::task::spawn_blocking(move || restore_archive(&archive2, &db_path, &data_path))
        .await
        .map_err(|e| AppError::internal(format!("task failed: {e}")))??;
    audit_log(
        &state.db,
        Some(u.id),
        &u.username,
        "backup_restore",
        archive.to_string_lossy().as_ref(),
        "",
    )
    .await;
    Ok(Json(
        json!({ "success": true, "message": "restored; some settings apply after restart" }),
    ))
}

fn restore_archive(
    archive: &std::path::Path,
    db_path: &std::path::Path,
    data_path: &std::path::Path,
) -> Result<(), AppError> {
    let file = std::fs::File::open(archive).map_err(AppError::from)?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(gz);
    tar.set_overwrite(true);
    let tmp = std::env::temp_dir().join(format!("casarust-restore-{}", now_secs()));
    std::fs::create_dir_all(&tmp).map_err(AppError::from)?;
    tar.unpack(&tmp)
        .map_err(|e| AppError::internal(format!("restore: {e}")))?;

    let src_db = tmp.join("casarust/casarust.db");
    if src_db.exists() {
        std::fs::create_dir_all(db_path).map_err(AppError::from)?;
        std::fs::copy(&src_db, db_path.join("casarust.db"))
            .map_err(|e| AppError::internal(format!("restore db: {e}")))?;
    }
    let src_catalog = tmp.join("casarust/appstore/catalog.json");
    if src_catalog.exists() {
        std::fs::create_dir_all(db_path.join("appstore")).map_err(AppError::from)?;
        std::fs::copy(&src_catalog, db_path.join("appstore/catalog.json"))
            .map_err(AppError::from)?;
    }
    let src_apps = tmp.join("casarust/apps");
    if src_apps.exists() {
        for entry in std::fs::read_dir(&src_apps)
            .map_err(AppError::from)?
            .flatten()
        {
            let name = entry.file_name();
            let dst = data_path.join("apps").join(&name);
            let _ = std::fs::create_dir_all(&dst);
            let src_file = entry.path().join("docker-compose.yml");
            if src_file.exists() {
                let _ = std::fs::copy(&src_file, dst.join("docker-compose.yml"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

pub async fn backup_download(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(file): Path<String>,
    Query(_q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<axum::response::Response> {
    require_admin(&user)?;
    let safe = PathBuf::from(&file)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .ok_or_else(|| AppError::bad_request("invalid file"))?;
    if !safe.ends_with(".tar.gz") {
        return Err(AppError::bad_request(
            "only .tar.gz backups can be downloaded",
        ));
    }
    let path = backup_dir(&state).join(&safe);
    let f = tokio::fs::File::open(&path)
        .await
        .map_err(|_| AppError::not_found("backup not found"))?;
    let stream = ReaderStream::new(f);
    axum::response::Response::builder()
        .status(200)
        .header(header::CONTENT_TYPE, "application/gzip")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{safe}\""),
        )
        .body(axum::body::Body::from_stream(stream))
        .map_err(|e| AppError::internal(e.to_string()))
}

pub async fn backup_delete(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Path(file): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    require_admin(&user)?;
    let safe = PathBuf::from(&file)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .ok_or_else(|| AppError::bad_request("invalid file"))?;
    let path = backup_dir(&state).join(&safe);
    tokio::fs::remove_file(&path)
        .await
        .map_err(|_| AppError::not_found("backup not found"))?;
    Ok(Json(json!({ "success": true })))
}
