use axum::extract::{Multipart, Query, State};
use axum::http::header;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_util::io::ReaderStream;

use crate::auth::{require_user, AppState, AuthedUser};
use crate::db::now_secs;
use crate::error::{ApiResult, AppError};
use sqlx::Row;

pub type TaskMap = std::sync::Mutex<HashMap<u64, TaskInfo>>;

#[derive(Clone)]
pub struct TaskInfo {
    pub kind: String,
    pub status: String,
    pub processed: usize,
    pub total: usize,
    pub error: Option<String>,
}

pub struct PathGuard {
    canonical: PathBuf,
}

/// Resolves `p` (relative to `base` if p is relative), canonicalizes it and every
/// ancestor that exists, and rejects:
///  - paths that escape the configured file roots (symlink escape / traversal)
///  - paths inside write-protected directories (for write operations)
pub fn guard_path(state: &AppState, raw: &str, write: bool) -> Result<PathGuard, AppError> {
    if raw.contains('\0') {
        return Err(AppError::bad_request("path contains null byte"));
    }
    let path = PathBuf::from(raw);
    let path = if path.is_absolute() {
        path
    } else {
        state.config.data_path().join(path)
    };

    // Canonicalize the deepest existing ancestor; non-existent tail is appended verbatim.
    let canonical = canonicalize_smart(&path)?;

    let roots: Vec<PathBuf> = state
        .config
        .security
        .file_roots
        .iter()
        .map(PathBuf::from)
        .collect();
    if !roots.iter().any(|root| canonical.starts_with(root)) {
        return Err(AppError::forbidden("path is outside allowed file roots"));
    }
    if write {
        for protected in &state.config.security.write_protected_paths {
            let p = PathBuf::from(protected);
            if canonical.starts_with(&p) {
                return Err(AppError::forbidden(format!(
                    "{protected} is write-protected by policy"
                )));
            }
        }
    }
    Ok(PathGuard { canonical })
}

impl PathGuard {
    pub fn path(&self) -> &Path {
        &self.canonical
    }
}

fn canonicalize_smart(path: &Path) -> Result<PathBuf, AppError> {
    if let Ok(c) = path.canonicalize() {
        return Ok(c);
    }
    let mut existing = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(c) = existing.canonicalize() {
            let mut result = c;
            for part in tail.iter().rev() {
                result.push(part);
            }
            return Ok(result);
        }
        match existing.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                if !existing.pop() {
                    return Err(AppError::bad_request("invalid path"));
                }
            }
            None => return Err(AppError::bad_request("invalid path")),
        }
    }
}

/// After a create/move/copy, re-verify the target's real location (anti-symlink-swap).
fn verify_within(path: &Path, state: &AppState) -> Result<(), AppError> {
    let canonical = canonicalize_smart(path)?;
    let roots: Vec<PathBuf> = state
        .config
        .security
        .file_roots
        .iter()
        .map(PathBuf::from)
        .collect();
    if !roots.iter().any(|root| canonical.starts_with(root)) {
        return Err(AppError::forbidden("target escaped allowed file roots"));
    }
    Ok(())
}

async fn dir_list(state: &AppState, path: &str, show_hidden: bool) -> ApiResult<serde_json::Value> {
    let guard = guard_path(state, path, false)?;
    let mut entries: Vec<serde_json::Value> = Vec::new();
    let mut reader = tokio::fs::read_dir(guard.path())
        .await
        .map_err(AppError::from)?;
    while let Some(entry) = reader.next_entry().await.map_err(AppError::from)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let meta = entry.metadata().await.ok();
        let (is_dir, size, modified) = match &meta {
            Some(m) => (
                m.is_dir(),
                if m.is_dir() { 0 } else { m.len() },
                m.modified().ok().and_then(|t| {
                    t.duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_secs() as i64)
                }),
            ),
            None => (false, 0, None),
        };
        entries.push(json!({
            "name": name,
            "is_dir": is_dir,
            "size": size,
            "mode": meta.as_ref().map(unix_mode).unwrap_or(None),
            "modified": modified,
        }));
    }
    entries.sort_by(|a, b| {
        let da = a.get("is_dir").and_then(|v| v.as_bool()).unwrap_or(false);
        let db_ = b.get("is_dir").and_then(|v| v.as_bool()).unwrap_or(false);
        match (da, db_) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .cmp(b.get("name").and_then(|v| v.as_str()).unwrap_or("")),
        }
    });
    Ok(
        json!({ "success": true, "data": { "path": guard.path().to_string_lossy(), "files": entries } }),
    )
}

fn unix_mode(m: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(m.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub path: String,
    #[serde(default)]
    pub show_hidden: Option<bool>,
}

pub async fn folder_list(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    dir_list(&state, &q.path, q.show_hidden.unwrap_or(false))
        .await
        .map(Json)
}

#[derive(Deserialize)]
pub struct MkdirRequest {
    pub path: String,
}

pub async fn folder_mkdir(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<MkdirRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let guard = guard_path(&state, &body.path, true)?;
    tokio::fs::create_dir_all(guard.path())
        .await
        .map_err(AppError::from)?;
    verify_within(guard.path(), &state)?;
    Ok(Json(
        json!({ "success": true, "data": { "path": guard.path().to_string_lossy() } }),
    ))
}

#[derive(Deserialize)]
pub struct RenameRequest {
    pub old_path: String,
    pub new_path: String,
}

pub async fn rename_path(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<RenameRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let src = guard_path(&state, &body.old_path, true)?;
    let dst = guard_path(&state, &body.new_path, true)?;
    if src.path() == dst.path() {
        return Err(AppError::bad_request("source and destination are the same"));
    }
    tokio::fs::rename(src.path(), dst.path())
        .await
        .map_err(AppError::from)?;
    verify_within(dst.path(), &state)?;
    Ok(Json(json!({ "success": true })))
}

#[derive(Deserialize)]
pub struct CreateFileRequest {
    pub path: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub overwrite: bool,
}

pub async fn file_create(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<CreateFileRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let guard = guard_path(&state, &body.path, true)?;
    if guard.path().exists() && !body.overwrite {
        return Err(AppError::conflict("file already exists"));
    }
    tokio::fs::write(guard.path(), body.content.as_bytes())
        .await
        .map_err(AppError::from)?;
    verify_within(guard.path(), &state)?;
    Ok(Json(
        json!({ "success": true, "data": { "path": guard.path().to_string_lossy() } }),
    ))
}

pub async fn file_read(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let guard = guard_path(&state, &q.path, false)?;
    if guard.path().is_dir() {
        return Err(AppError::bad_request("path is a directory"));
    }
    let meta = tokio::fs::metadata(guard.path())
        .await
        .map_err(AppError::from)?;
    if meta.len() > 4 * 1024 * 1024 {
        return Err(AppError::bad_request(
            "file too large for text read; use download",
        ));
    }
    let content = tokio::fs::read(guard.path())
        .await
        .map_err(AppError::from)?;
    let text = String::from_utf8_lossy(&content);
    Ok(Json(
        json!({ "success": true, "data": { "path": q.path, "content": text } }),
    ))
}

pub async fn file_write(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<CreateFileRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    file_create(State(state), user, Json(body)).await
}

pub async fn file_download(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Query(q): Query<ListQuery>,
) -> ApiResult<axum::response::Response> {
    require_user(&user)?;
    let guard = guard_path(&state, &q.path, false)?;
    let meta = tokio::fs::metadata(guard.path())
        .await
        .map_err(AppError::from)?;
    if meta.is_dir() {
        let stem = guard
            .path()
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "archive".to_string());
        let tmp = std::env::temp_dir().join(format!("casarust-dl-{}-{}.tar.gz", now_secs(), stem));
        let src = guard.path().to_path_buf();
        let tmp2 = tmp.clone();
        tokio::task::spawn_blocking(move || archive_dir(&src, &tmp2))
            .await
            .map_err(|e| AppError::internal(format!("archive task failed: {e}")))??;
        let file = tokio::fs::File::open(&tmp).await.map_err(AppError::from)?;
        let stream = ReaderStream::new(file);
        let filename = format!("{stem}.tar.gz");
        let resp = axum::response::Response::builder()
            .status(200)
            .header(header::CONTENT_TYPE, "application/gzip")
            .header(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            )
            .body(axum::body::Body::from_stream(stream))
            .map_err(|e| AppError::internal(e.to_string()))?;
        Ok(resp)
    } else {
        let file = tokio::fs::File::open(guard.path())
            .await
            .map_err(AppError::from)?;
        let stream = ReaderStream::new(file);
        let filename = guard
            .path()
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let resp = axum::response::Response::builder()
            .status(200)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            )
            .body(axum::body::Body::from_stream(stream))
            .map_err(|e| AppError::internal(e.to_string()))?;
        Ok(resp)
    }
}

fn archive_dir(src: &Path, dst: &Path) -> Result<(), AppError> {
    let file = std::fs::File::create(dst).map_err(AppError::from)?;
    let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut tar = tar::Builder::new(enc);
    tar.follow_symlinks(false);
    tar.append_dir_all(".", src)
        .map_err(|e| AppError::internal(format!("archive failed: {e}")))?;
    tar.into_inner()
        .and_then(|e| e.finish())
        .map_err(|e| AppError::internal(format!("archive failed: {e}")))?;
    Ok(())
}

#[derive(Deserialize)]
pub struct SizeQuery {
    pub path: String,
}

pub async fn folder_size(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Query(q): Query<SizeQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let guard = guard_path(&state, &q.path, false)?;
    let path = guard.path().to_path_buf();
    let (files, dirs, size) = tokio::task::spawn_blocking(move || scan_size(&path))
        .await
        .map_err(|e| AppError::internal(format!("task failed: {e}")))??;
    Ok(Json(
        json!({ "success": true, "data": { "files": files, "dirs": dirs, "size": size } }),
    ))
}

fn scan_size(path: &Path) -> Result<(u64, u64, u64), AppError> {
    let mut files = 0u64;
    let mut dirs = 0u64;
    let mut size = 0u64;
    let mut stack = vec![path.to_path_buf()];
    let mut visited = 0u32;
    while let Some(p) = stack.pop() {
        visited += 1;
        if visited > 500_000 {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&p) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                dirs += 1;
                stack.push(entry.path());
            } else if meta.is_file() {
                files += 1;
                size += meta.len();
            }
        }
    }
    Ok((files, dirs, size))
}

pub async fn file_upload(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Query(q): Query<ListQuery>,
    mut multipart: Multipart,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let dir = guard_path(&state, &q.path, true)?;
    let mut uploaded = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::bad_request(format!("multipart: {e}")))?
    {
        let Some(filename) = field.file_name().map(|s| s.to_string()) else {
            continue;
        };
        let filename = filename.rsplit('/').next().unwrap_or(&filename).to_string();
        let data = field
            .bytes()
            .await
            .map_err(|e| AppError::bad_request(format!("upload read: {e}")))?;
        if filename.contains("..") || filename.contains('\0') || filename.contains('/') {
            return Err(AppError::bad_request("invalid filename"));
        }
        let target = dir.path().join(&filename);
        tokio::fs::write(&target, &data)
            .await
            .map_err(AppError::from)?;
        verify_within(&target, &state)?;
        uploaded.push(
            json!({ "name": filename, "size": data.len(), "path": target.to_string_lossy() }),
        );
    }
    Ok(Json(json!({ "success": true, "data": uploaded })))
}

#[derive(Deserialize)]
pub struct DeleteRequest {
    pub paths: Vec<String>,
}

pub async fn batch_delete(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<DeleteRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    if body.paths.is_empty() || body.paths.len() > 1000 {
        return Err(AppError::bad_request("paths must contain 1..1000 entries"));
    }
    let mut deleted = Vec::new();
    for p in &body.paths {
        let guard = guard_path(&state, p, true)?;
        let meta = tokio::fs::symlink_metadata(guard.path())
            .await
            .map_err(AppError::from)?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            tokio::fs::remove_dir_all(guard.path())
                .await
                .map_err(AppError::from)?;
        } else {
            tokio::fs::remove_file(guard.path())
                .await
                .map_err(AppError::from)?;
        }
        deleted.push(p.clone());
    }
    Ok(Json(json!({ "success": true, "data": deleted })))
}

#[derive(Deserialize)]
pub struct OperateRequest {
    #[serde(rename = "type")]
    pub kind: String,
    pub sources: Vec<String>,
    pub dst: String,
}

static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(1);

pub async fn batch_operate(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<OperateRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    if body.kind != "copy" && body.kind != "move" {
        return Err(AppError::bad_request("type must be copy or move"));
    }
    if body.sources.is_empty() || body.sources.len() > 1000 {
        return Err(AppError::bad_request(
            "sources must contain 1..1000 entries",
        ));
    }
    let dst = guard_path(&state, &body.dst, true)?;
    if !dst.path().is_dir() {
        return Err(AppError::bad_request("destination must be a directory"));
    }
    let mut sources = Vec::new();
    for s in &body.sources {
        sources.push(guard_path(&state, s, true)?.path().to_path_buf());
    }
    let id = NEXT_TASK_ID.fetch_add(1, Ordering::SeqCst);
    let total = sources.len();
    state.tasks.lock().unwrap().insert(
        id,
        TaskInfo {
            kind: body.kind.clone(),
            status: "running".into(),
            processed: 0,
            total,
            error: None,
        },
    );
    let tasks = state.tasks.clone();
    let kind = body.kind.clone();
    tokio::spawn(async move {
        let mut error = None;
        let mut processed = 0usize;
        for src in &sources {
            let Some(name) = src.file_name() else {
                continue;
            };
            let target = dst.path().join(name);
            let result = if kind == "copy" {
                copy_recursive(src, &target).await
            } else {
                let renamed = tokio::fs::rename(src, &target).await;
                let done = match renamed {
                    Ok(()) => Ok(()),
                    Err(_) => copy_recursive(src, &target).await,
                };
                match done {
                    Ok(()) => match tokio::fs::remove_dir_all(src).await {
                        Ok(()) => Ok(()),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(e),
                }
            };
            if let Err(e) = result {
                error = Some(format!("{}: {e}", src.display()));
                break;
            }
            processed += 1;
            if let Ok(mut map) = tasks.lock() {
                if let Some(t) = map.get_mut(&id) {
                    t.processed = processed;
                }
            }
        }
        if let Ok(mut map) = tasks.lock() {
            if let Some(t) = map.get_mut(&id) {
                t.status = if error.is_some() {
                    "failed".into()
                } else {
                    "done".into()
                };
                t.error = error;
                t.processed = processed;
            }
        }
    });
    Ok(Json(json!({ "success": true, "data": { "task_id": id } })))
}

fn copy_recursive<'a>(
    src: &'a Path,
    dst: &'a Path,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), std::io::Error>> + Send + 'a>> {
    Box::pin(async move {
        let meta = tokio::fs::symlink_metadata(src).await?;
        if meta.file_type().is_symlink() {
            let target = tokio::fs::read_link(src).await?;
            return tokio::fs::symlink(target, dst).await;
        }
        if meta.is_dir() {
            tokio::fs::create_dir_all(dst).await?;
            let mut rd = tokio::fs::read_dir(src).await?;
            while let Some(entry) = rd.next_entry().await? {
                copy_recursive(&entry.path(), &dst.join(entry.file_name())).await?;
            }
            Ok(())
        } else {
            tokio::fs::copy(src, dst).await.map(|_| ())
        }
    })
}

pub async fn batch_task_status(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    axum::extract::Path(id): axum::extract::Path<u64>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let info = state.tasks.lock().unwrap().get(&id).cloned();
    match info {
        Some(t) => Ok(Json(json!({ "success": true, "data": {
            "id": id, "kind": t.kind, "status": t.status, "processed": t.processed,
            "total": t.total, "error": t.error,
        } }))),
        None => Err(AppError::not_found("task not found")),
    }
}

/// Implements CasaOS /v1/other/search: filename search under a root (bounded).
#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub path: Option<String>,
    pub keywords: String,
}

pub async fn search(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let root = q.path.unwrap_or_else(|| "/".to_string());
    let guard = guard_path(&state, &root, false)?;
    let needle = q.keywords.to_lowercase();
    if needle.is_empty() {
        return Err(AppError::bad_request("keywords required"));
    }
    let path = guard.path().to_path_buf();
    let results = tokio::task::spawn_blocking(move || search_files(&path, &needle))
        .await
        .map_err(|e| AppError::internal(format!("task failed: {e}")))?;
    Ok(Json(json!({ "success": true, "data": results })))
}

fn search_files(root: &Path, needle: &str) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0u32;
    while let Some(p) = stack.pop() {
        visited += 1;
        if visited > 20_000 || out.len() >= 200 {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&p) else {
            continue;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else { continue };
            if name.to_lowercase().contains(needle) {
                out.push(json!({
                    "name": name,
                    "path": entry.path().to_string_lossy(),
                    "is_dir": meta.is_dir(),
                    "size": if meta.is_file() { meta.len() } else { 0 },
                }));
            }
            if meta.is_dir() && out.len() < 200 {
                stack.push(entry.path());
            }
        }
    }
    out
}

pub async fn shares_list(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let rows = sqlx::query("SELECT id, path, name, created_at FROM shares ORDER BY id")
        .fetch_all(&state.db)
        .await
        .map_err(AppError::from)?;
    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({ "id": r.get::<i64, _>("id"), "path": r.get::<String, _>("path"),
                    "name": r.get::<String, _>("name"), "created_at": r.get::<i64, _>("created_at") })
        })
        .collect();
    Ok(Json(json!({ "success": true, "data": items })))
}

#[derive(Deserialize)]
pub struct ShareRequest {
    pub path: String,
    pub name: String,
}

pub async fn shares_create(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<ShareRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let guard = guard_path(&state, &body.path, false)?;
    if !guard.path().is_dir() {
        return Err(AppError::bad_request("share path must be a directory"));
    }
    let path_str = guard.path().to_string_lossy().into_owned();
    let res = sqlx::query("INSERT INTO shares (path, name, created_at) VALUES (?, ?, ?)")
        .bind(&path_str)
        .bind(body.name.trim())
        .bind(now_secs())
        .execute(&state.db)
        .await;
    if res.is_err() {
        return Err(AppError::conflict("share already exists"));
    }
    Ok(Json(json!({ "success": true })))
}

pub async fn shares_delete(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let res = sqlx::query("DELETE FROM shares WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(AppError::from)?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found("share not found"));
    }
    Ok(Json(json!({ "success": true })))
}
