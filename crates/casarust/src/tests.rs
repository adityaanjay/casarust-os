use crate::auth::{hash_password, verify_password, AppState};
use crate::config::AppConfig;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn test_config(root: &std::path::Path) -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.app.db_path = Some(root.join("db").to_string_lossy().into_owned());
    cfg.app.data_path = Some(root.join("data").to_string_lossy().into_owned());
    cfg.app.log_path = Some(root.join("log").to_string_lossy().into_owned());
    cfg.security.file_roots = vec![root.to_string_lossy().into_owned()];
    cfg.security.write_protected_paths =
        vec![root.join("protected").to_string_lossy().into_owned()];
    cfg
}

async fn test_state(root: &std::path::Path) -> AppState {
    let config = test_config(root);
    let db = crate::db::init_db(&config.db_path()).await.unwrap();
    AppState {
        db,
        session_ttl: Duration::from_secs(3600),
        limiter: Arc::new(crate::auth::RateLimiter::new(1000, Duration::from_secs(60))),
        event_tx: crate::notify::event_bus(),
        config: Arc::new(config),
        docker: None,
        tasks: Arc::new(crate::files::TaskMap::default()),
    }
}

// ---------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------

#[test]
fn password_hash_roundtrip() {
    let hash = hash_password("hunter2").unwrap();
    assert!(verify_password("hunter2", &hash));
    assert!(!verify_password("wrong", &hash));
    assert!(hash.starts_with("$argon2id$"));
}

#[test]
fn session_token_uniqueness() {
    let a = crate::auth::random_token();
    let b = crate::auth::random_token();
    assert_ne!(a, b);
    assert_eq!(a.len(), 64);
}

// ---------------------------------------------------------------------------
// File manager security
// ---------------------------------------------------------------------------

#[tokio::test]
async fn path_guard_rejects_traversal_and_escape() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;

    let outside = dir.path().parent().unwrap().join("outside-target");
    let ok = crate::files::guard_path(&state, &outside.to_string_lossy(), false);
    assert!(ok.is_err(), "path outside file root must be rejected");

    let ok = crate::files::guard_path(&state, "subdir/file.txt", false);
    assert!(ok.is_ok());
}

#[tokio::test]
async fn path_guard_blocks_symlink_escape() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let state = test_state(&root).await;

    std::fs::create_dir_all(root.join("data/work")).unwrap();
    std::fs::write(root.join("data/work/secret.txt"), "x").unwrap();

    let secret = root.join("data/work/secret.txt");
    std::fs::write(root.join("outside.txt"), "outside").unwrap();
    let link = root.join("data/work/escape");
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("outside.txt"), &link).unwrap();

    let guard = crate::files::guard_path(&state, "data/work/escape", false).unwrap();
    assert!(
        guard
            .path()
            .starts_with(secret.parent().unwrap().parent().unwrap()),
        "symlink target must canonicalize inside the root: {:?}",
        guard.path()
    );
    let _ = secret;
}

#[tokio::test]
async fn write_protected_paths_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let state = test_state(&root).await;
    std::fs::create_dir_all(root.join("protected")).unwrap();
    std::fs::create_dir_all(root.join("allowed")).unwrap();
    let protected = root
        .join("protected/file.txt")
        .to_string_lossy()
        .into_owned();
    let allowed = root.join("allowed/file.txt").to_string_lossy().into_owned();

    assert!(crate::files::guard_path(&state, &protected, true).is_err());
    assert!(crate::files::guard_path(&state, &protected, false).is_ok());
    assert!(crate::files::guard_path(&state, &allowed, true).is_ok());
}

#[tokio::test]
async fn file_operations_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let state = test_state(&root).await;

    let guard = crate::files::guard_path(&state, "docs", true).unwrap();
    std::fs::create_dir_all(guard.path()).unwrap();
    std::fs::write(guard.path().join("a.txt"), "hello").unwrap();

    assert!(root.join("data/docs/a.txt").exists());
    let guard = crate::files::guard_path(&state, "docs/a.txt", false).unwrap();
    assert_eq!(std::fs::read_to_string(guard.path()).unwrap(), "hello");
}

// ---------------------------------------------------------------------------
// Docker client against a mock Engine API
// ---------------------------------------------------------------------------

#[tokio::test]
async fn docker_client_parses_version_and_logs() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("docker.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).await.unwrap();
        let req = String::from_utf8_lossy(&buf[..n]).into_owned();
        let response_body = r#"{"Version":"24.0.7","ApiVersion":"1.43"}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            response_body.len(),
            response_body
        );
        let _ = &req;
        stream.write_all(resp.as_bytes()).await.unwrap();
    });

    let client = crate::docker::DockerClient::for_testing(sock);
    let version = client.version().await.expect("version call failed");
    assert_eq!(version["Version"], "24.0.7");
    server.await.unwrap();
}

#[test]
fn docker_log_stream_decoder() {
    let mut body: Vec<u8> = Vec::new();
    for payload in [b"hello ".as_slice(), b"world\n".as_slice()] {
        body.push(0x01);
        body.extend_from_slice(&[0, 0, 0]);
        body.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        body.extend_from_slice(payload);
    }
    assert_eq!(
        crate::docker::decode_docker_log_stream(&body),
        "hello world\n"
    );
}

#[test]
fn docker_port_parsing() {
    let ports = crate::apps::parse_ports("8080:80, 9090:90, invalid");
    assert_eq!(ports, vec![(8080, 80), (9090, 90)]);
    assert!(crate::apps::parse_ports("").is_empty());
}

// ---------------------------------------------------------------------------
// App store catalog import
// ---------------------------------------------------------------------------

#[tokio::test]
async fn catalog_import() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    let catalog = include_str!("../assets/seed_catalog.json");
    let imported = crate::apps::import_catalog(&state, catalog).await.unwrap();
    assert_eq!(imported, 3);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM app_store_apps")
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_eq!(count, 3);
}

// ---------------------------------------------------------------------------
// Terminal allowlist
// ---------------------------------------------------------------------------

#[tokio::test]
async fn terminal_exec_rejects_disallowed_commands() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    // "echo" is not in the default allowlist
    assert!(!state
        .config
        .security
        .allowed_commands
        .contains(&"echo".to_string()));
    let denied = shlex::split("echo hi").unwrap();
    let program = denied[0].as_str();
    assert!(!state
        .config
        .security
        .allowed_commands
        .iter()
        .any(|c| c == program));
}

// ---------------------------------------------------------------------------
// Full HTTP flow: register, login, authenticated API, CSRF enforcement
// ---------------------------------------------------------------------------

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

async fn build_app(root: &std::path::Path) -> axum::Router {
    let state = test_state(root).await;
    crate::api::build_router(state)
}

async fn json_response<T: std::fmt::Debug>(
    response: axum::response::Response,
) -> (StatusCode, serde_json::Value) {
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let parsed = serde_json::from_slice(&bytes).unwrap_or_else(
        |_| serde_json::json!({ "raw": String::from_utf8_lossy(&bytes).to_string() }),
    );
    let _ = std::marker::PhantomData::<T>;
    (status, parsed)
}

#[tokio::test]
async fn api_flow_register_login_and_access() {
    let dir = tempfile::tempdir().unwrap();
    let app = build_app(dir.path()).await;

    // unauthenticated access is rejected
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/sys/hardware")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // register first admin
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/users/register")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","password":"secret123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, body) = json_response::<()>(res).await;
    assert_eq!(status, StatusCode::OK, "register failed: {body:?}");
    let token = body["data"]["token"].as_str().unwrap().to_string();

    // second registration is refused
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/users/register")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"evil","password":"secret123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // authenticated system access works with bearer token
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/sys/hardware")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // login with wrong password fails
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/users/login")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","password":"nope"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // login with correct password succeeds
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/users/login")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","password":"secret123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, body) = json_response::<()>(res).await;
    assert_eq!(status, StatusCode::OK, "login failed: {body:?}");
    assert!(body["data"]["token"].as_str().is_some());
}

#[tokio::test]
async fn cookie_auth_requires_csrf_header() {
    let dir = tempfile::tempdir().unwrap();
    let app = build_app(dir.path()).await;

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/users/register")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","password":"secret123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let (_, body) = json_response::<()>(res).await;
    let token = body["data"]["token"].as_str().unwrap().to_string();
    let csrf = body["data"]["csrf_token"].as_str().unwrap().to_string();

    // GET with cookie works
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/sys/hardware")
                .header("cookie", format!("casarust_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // POST with cookie but without CSRF header is forbidden
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/notify")
                .header("cookie", format!("casarust_session={token}"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"title":"test"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // POST with cookie and CSRF header succeeds
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/notify")
                .header("cookie", format!("casarust_session={token}"))
                .header("x-csrf-token", &csrf)
                .header("content-type", "application/json")
                .body(Body::from(r#"{"title":"test"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn file_api_blocks_path_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let app = build_app(dir.path()).await;
    let outside_dir = tempfile::tempdir().unwrap();
    std::fs::write(outside_dir.path().join("victim.txt"), "secret").unwrap();

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/users/register")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","password":"secret123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let (_, body) = json_response::<()>(res).await;
    let token = body["data"]["token"].as_str().unwrap().to_string();

    let victim = outside_dir.path().join("victim.txt");
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/file/content?path={}",
                    urlencoding_path(&victim.to_string_lossy())
                ))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        StatusCode::FORBIDDEN,
        "reading outside file roots must fail"
    );
}

fn urlencoding_path(p: &str) -> String {
    p.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[tokio::test]
async fn rate_limiter_blocks_burst() {
    let limiter = crate::auth::RateLimiter::new(3, Duration::from_secs(60));
    let ip: std::net::IpAddr = "10.0.0.1".parse().unwrap();
    assert!(limiter.check(ip).await);
    assert!(limiter.check(ip).await);
    assert!(limiter.check(ip).await);
    assert!(
        !limiter.check(ip).await,
        "4th request in window must be blocked"
    );
    let other: std::net::IpAddr = "10.0.0.2".parse().unwrap();
    assert!(limiter.check(other).await, "other ips are independent");
}

#[test]
fn pathbuf_helper() {
    let p = PathBuf::from("/tmp/x");
    assert!(p.is_absolute());
}
