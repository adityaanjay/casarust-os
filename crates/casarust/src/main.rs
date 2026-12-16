mod api;
mod apps;
mod auth;
mod backup;
mod config;
mod db;
mod docker;
mod docker_api;
mod error;
mod files;
mod logging;
mod notify;
mod settings;
mod sysmon;
mod sysmon_net;
mod terminal;
mod users;

#[cfg(test)]
mod tests;

use std::sync::Arc;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut config_path: Option<String> = None;
    let mut port_override: Option<u16> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-v" => {
                println!("casarust v{}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--config" | "-c" => {
                config_path = args.next();
            }
            "--port" | "-p" => {
                port_override = args.next().and_then(|v| v.parse().ok());
            }
            other => {
                eprintln!(
                    "unknown argument: {other}\nusage: casarust [-c config] [-p port] [--version]"
                );
                std::process::exit(2);
            }
        }
    }

    let config = match config::AppConfig::load(config_path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fatal: {e}");
            std::process::exit(1);
        }
    };
    logging::init(&config.log_path());

    let start = std::time::Instant::now();
    let database = db::init_db(&config.db_path())
        .await
        .expect("database init failed");
    let event_tx = notify::event_bus();
    let docker_client = docker::DockerClient::detect();
    match &docker_client {
        Some(_) => tracing::info!("docker engine detected"),
        None => tracing::warn!("docker socket not found; docker and app management disabled"),
    }

    let limiter = Arc::new(auth::RateLimiter::new(
        config.security.rate_limit_per_minute,
        std::time::Duration::from_secs(60),
    ));
    let state = auth::AppState {
        db: database,
        session_ttl: std::time::Duration::from_secs(config.security.session_ttl_hours * 3600),
        limiter,
        event_tx,
        config: Arc::new(config.clone()),
        docker: docker_client.map(Arc::new),
        tasks: Arc::new(files::TaskMap::default()),
    };

    let port = port_override.unwrap_or(config.server.http_port);
    let app = api::build_router(state)
        .layer(axum::extract::DefaultBodyLimit::max(
            config.security.max_request_body_mb * 1024 * 1024,
        ))
        .into_make_service();

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .expect("cannot bind listen address");
    tracing::info!(
        "casarust v{} listening on 0.0.0.0:{port} (startup {:?})",
        env!("CARGO_PKG_VERSION"),
        start.elapsed()
    );

    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("shutting down");
    };
    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        tracing::error!("server error: {e}");
        std::process::exit(1);
    }
}
