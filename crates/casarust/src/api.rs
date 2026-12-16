use axum::routing::{delete, get, post, put};
use axum::Router;
use include_dir::{include_dir, Dir};

use crate::apps;
use crate::auth;
use crate::backup;
use crate::docker_api;
use crate::files;
use crate::notify;
use crate::settings;
use crate::sysmon;
use crate::terminal;
use crate::users;

static FRONTEND: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../frontend");

pub fn build_router(state: auth::AppState) -> Router {
    let api_router = Router::new()
        .route("/api/health", get(health))
        .route("/api/v1/users/status", get(auth::users_status))
        .route("/api/v1/users/register", post(auth::users_register))
        .route("/api/v1/users/login", post(auth::users_login))
        .route("/api/v1/users/logout", post(auth::users_logout))
        .route(
            "/api/v1/users/current",
            get(users::users_current).put(users::users_update_current),
        )
        .route(
            "/api/v1/users/current/password",
            put(users::users_change_password),
        )
        .route(
            "/api/v1/users/current/custom/{key}",
            get(users::users_custom_get)
                .post(users::users_custom_set)
                .delete(users::users_custom_delete),
        )
        .route(
            "/api/v1/users",
            get(users::users_list).post(users::users_create),
        )
        .route("/api/v1/users/{id}", delete(users::users_delete))
        .route("/api/v1/sys/hardware", get(sysmon::sys_hardware))
        .route("/api/v1/sys/utilization", get(sysmon::sys_utilization))
        .route("/api/v1/sys/disks", get(sysmon::sys_disks))
        .route("/api/v1/sys/networks", get(sysmon::sys_networks))
        .route("/api/v1/sys/version", get(sysmon::sys_version))
        .route("/api/v1/sys/logs", get(sysmon::sys_logs))
        .route("/api/v1/sys/stop", post(sysmon::sys_stop))
        .route("/api/v1/port", get(sysmon::port_list))
        .route("/api/v1/port/state/{port}", get(sysmon::port_check))
        .route(
            "/api/v1/folder",
            get(files::folder_list).post(files::folder_mkdir),
        )
        .route("/api/v1/folder/name", put(files::rename_path))
        .route("/api/v1/folder/size", get(files::folder_size))
        .route(
            "/api/v1/file",
            get(files::file_download).post(files::file_create),
        )
        .route(
            "/api/v1/file/content",
            get(files::file_read).put(files::file_write),
        )
        .route("/api/v1/file/upload", post(files::file_upload))
        .route(
            "/api/v1/batch",
            get(files::shares_list).delete(files::batch_delete),
        )
        .route("/api/v1/batch/task", post(files::batch_operate))
        .route("/api/v1/batch/{id}/task", get(files::batch_task_status))
        .route(
            "/api/v1/shares",
            post(files::shares_create).get(files::shares_list),
        )
        .route("/api/v1/shares/{id}", delete(files::shares_delete))
        .route("/api/v1/other/search", get(files::search))
        .route("/api/v1/terminal/exec", post(terminal::terminal_exec))
        .route("/api/v1/docker/version", get(docker_api::docker_version))
        .route("/api/v1/docker/info", get(docker_api::docker_info))
        .route(
            "/api/v1/docker/containers",
            get(docker_api::docker_containers),
        )
        .route("/api/v1/docker/images", get(docker_api::docker_images))
        .route(
            "/api/v1/docker/containers/{id}/{action}",
            post(docker_api::docker_container_action),
        )
        .route(
            "/api/v1/docker/containers/{id}/logs",
            get(docker_api::docker_container_logs),
        )
        .route("/api/v1/appstore", get(apps::appstore_list))
        .route(
            "/api/v1/appstore/categories",
            get(apps::appstore_categories),
        )
        .route("/api/v1/appstore/{id}", get(apps::appstore_get))
        .route("/api/v1/web/sync/appstore", post(apps::appstore_sync))
        .route(
            "/api/v1/apps",
            get(apps::apps_list).post(apps::apps_install),
        )
        .route(
            "/api/v1/apps/{id}",
            get(apps::apps_get).delete(apps::apps_uninstall),
        )
        .route("/api/v1/apps/{id}/{action}", post(apps::apps_action))
        .route("/api/v1/apps/{id}/logs", get(apps::apps_logs))
        .route(
            "/api/v1/notify",
            get(notify::notify_list).post(notify::notify_create),
        )
        .route("/api/v1/notify/{id}/read", put(notify::notify_mark_read))
        .route("/api/v1/notify/{id}", delete(notify::notify_delete))
        .route("/api/v1/notify/events", get(notify::notify_events))
        .route(
            "/api/v1/settings",
            get(settings::settings_get).post(settings::settings_set),
        )
        .route("/api/v1/settings/{key}", get(settings::settings_get_one))
        .route(
            "/api/v1/backup",
            post(backup::backup_create).get(backup::backup_list),
        )
        .route("/api/v1/backup/list", get(backup::backup_list))
        .route("/api/v1/backup/restore", post(backup::backup_restore))
        .route(
            "/api/v1/backup/{file}",
            get(backup::backup_download).delete(backup::backup_delete),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::auth_middleware,
        ));

    api_router.fallback(get(serve_frontend)).with_state(state)
}

async fn health() -> axum::Json<serde_json::Value> {
    axum::Json(
        serde_json::json!({ "success": true, "data": { "status": "ok", "version": env!("CARGO_PKG_VERSION") } }),
    )
}

async fn serve_frontend(uri: axum::http::Uri) -> axum::response::Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = FRONTEND.get_file(path) {
        return serve_file(file.contents(), mime_for(path));
    }
    // SPA fallback
    if let Some(index) = FRONTEND.get_file("index.html") {
        return serve_file(index.contents(), "text/html; charset=utf-8");
    }
    (axum::http::StatusCode::NOT_FOUND, "frontend not embedded").into_response()
}

fn serve_file(bytes: &'static [u8], mime: &'static str) -> axum::response::Response {
    axum::response::Response::builder()
        .header(axum::http::header::CONTENT_TYPE, mime)
        .header(axum::http::header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| {
            (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "serve error").into_response()
        })
}

fn mime_for(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "application/javascript",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    }
}

use axum::response::IntoResponse;
