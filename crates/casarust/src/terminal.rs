use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::auth::{audit_log, require_admin, AppState, AuthedUser};
use crate::error::{ApiResult, AppError};

/// Restricted terminal: executes only allowlisted command names, argv-split,
/// never through a shell. This intentionally replaces CasaOS's full web SSH
/// terminal; see docs/SECURITY.md.
#[derive(Deserialize)]
pub struct ExecRequest {
    pub command: String,
}

pub async fn terminal_exec(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    Json(body): Json<ExecRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = require_admin(&user)?;
    let argv = shlex::split(&body.command)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::bad_request("empty command"))?;
    let program = argv[0].rsplit('/').next().unwrap_or(&argv[0]).to_string();
    if !state.config.security.allowed_commands.contains(&program) {
        return Err(AppError::forbidden(format!(
            "command '{program}' is not in the allowlist"
        )));
    }
    // resolve the binary; refuse if it is not a regular executable file
    let resolved = which(&program)
        .await
        .ok_or_else(|| AppError::bad_request(format!("command '{program}' not found")))?;

    let cwd = state.config.data_path();
    let output = tokio::process::Command::new(&resolved)
        .args(&argv[1..])
        .current_dir(&cwd)
        .env_clear()
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("HOME", &cwd)
        .env("TERM", "xterm-256color")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| AppError::internal(format!("exec failed: {e}")))?;

    audit_log(
        &state.db,
        Some(u.id),
        &u.username,
        "terminal_exec",
        &argv.join(" "),
        "",
    )
    .await;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut combined = stdout.into_owned();
    combined.push_str(&stderr);
    Ok(Json(json!({
        "success": true,
        "data": {
            "exit_code": output.status.code().unwrap_or(-1),
            "output": combined,
        }
    })))
}

async fn which(program: &str) -> Option<std::path::PathBuf> {
    if program.contains('/') {
        let p = std::path::PathBuf::from(program);
        return if is_executable(&p) { Some(p) } else { None };
    }
    for dir in [
        "/usr/local/sbin",
        "/usr/local/bin",
        "/usr/sbin",
        "/usr/bin",
        "/sbin",
        "/bin",
    ] {
        let p = std::path::Path::new(dir).join(program);
        if is_executable(&p) {
            return Some(p);
        }
    }
    None
}

fn is_executable(p: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.is_file() && {
            std::fs::metadata(p)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        }
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}
