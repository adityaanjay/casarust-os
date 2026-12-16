use axum::extract::State;
use axum::Json;
use serde_json::json;
use sysinfo::{Components, Disks, Networks, System};

use crate::auth::{require_admin, require_user, AppState, AuthedUser};
use crate::error::ApiResult;

/// Bounded refresh scope: system handles are cached per call, no background polling.
fn fresh_system() -> System {
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_usage();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    sys
}

pub async fn sys_hardware(
    State(_state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let sys = fresh_system();
    let disks = Disks::new_with_refreshed_list();
    let total_disk: u64 = disks.iter().map(|d| d.total_space()).sum();
    Ok(Json(json!({
        "success": true,
        "data": {
            "hostname": System::name().unwrap_or_default(),
            "os": System::long_os_version().unwrap_or_default(),
            "kernel": System::kernel_version().unwrap_or_default(),
            "arch": System::cpu_arch(),
            "cpu_model": sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default(),
            "cpu_cores": sys.cpus().len(),
            "total_memory": sys.total_memory(),
            "total_disk": total_disk,
        }
    })))
}

pub async fn sys_utilization(
    State(_state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let mut sys = fresh_system();
    // two refreshes with a short wait for a meaningful cpu delta
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    sys.refresh_cpu_usage();
    sys.refresh_memory();

    let disks = Disks::new_with_refreshed_list();
    let mut total_disk: u64 = 0;
    let mut avail_disk: u64 = 0;
    for d in disks.list() {
        total_disk += d.total_space();
        avail_disk += d.available_space();
    }

    let networks = Networks::new_with_refreshed_list();
    let mut net_ifaces = Vec::new();
    for (name, data) in &networks {
        net_ifaces.push(json!({
            "name": name,
            "received": data.total_received(),
            "transmitted": data.total_transmitted(),
            "mac": data.mac_address().to_string(),
        }));
    }

    let components = Components::new_with_refreshed_list();
    let temps: Vec<serde_json::Value> = components
        .iter()
        .filter_map(|c| {
            c.temperature()
                .map(|t| json!({ "label": c.label(), "temperature": t }))
        })
        .collect();

    let cpus: Vec<f32> = sys.cpus().iter().map(|c| c.cpu_usage()).collect();
    let load = System::load_average();

    Ok(Json(json!({
        "success": true,
        "data": {
            "cpu_percent": cpus.iter().sum::<f32>() / cpus.len().max(1) as f32,
            "cpu_per_core": cpus,
            "load_avg": { "1": load.one, "5": load.five, "15": load.fifteen },
            "mem_total": sys.total_memory(),
            "mem_used": sys.used_memory(),
            "swap_total": sys.total_swap(),
            "swap_used": sys.used_swap(),
            "disk_total": total_disk,
            "disk_free": avail_disk,
            "networks": net_ifaces,
            "temperatures": temps,
            "uptime": System::uptime(),
            "processes": sys.processes().len(),
        }
    })))
}

pub async fn sys_disks(
    State(_state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let disks = Disks::new_with_refreshed_list();
    let items: Vec<serde_json::Value> = disks
        .list()
        .iter()
        .map(|d| {
            json!({
                "mount_point": d.mount_point().to_string_lossy(),
                "device": d.name().to_string_lossy(),
                "fs": d.file_system().to_string_lossy(),
                "kind": format!("{:?}", d.kind()),
                "removable": d.is_removable(),
                "total": d.total_space(),
                "available": d.available_space(),
            })
        })
        .collect();
    Ok(Json(json!({ "success": true, "data": items })))
}

pub async fn sys_networks(
    State(_state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let networks = Networks::new_with_refreshed_list();
    let ifaces: Vec<String> = networks.keys().cloned().collect();
    let addrs: Vec<serde_json::Value> = crate::sysmon_net::local_addresses()
        .into_iter()
        .map(|a| json!({ "ip": a.0, "iface": a.1 }))
        .collect();
    Ok(Json(
        json!({ "success": true, "data": { "interfaces": ifaces, "addresses": addrs } }),
    ))
}

pub async fn port_list(
    State(_state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let listeners = crate::sysmon_net::listening_ports();
    Ok(Json(json!({ "success": true, "data": listeners })))
}

pub async fn port_check(
    State(_state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
    axum::extract::Path(port): axum::extract::Path<u16>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let in_use = crate::sysmon_net::listening_ports()
        .iter()
        .any(|p| p.get("port").and_then(|v| v.as_u64()) == Some(port as u64));
    Ok(Json(
        json!({ "success": true, "data": { "port": port, "in_use": in_use } }),
    ))
}

pub async fn sys_version(
    State(_state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    let current = env!("CARGO_PKG_VERSION").to_string();
    Ok(Json(json!({
        "success": true,
        "data": {
            "current": current.clone(),
            "latest": current,
            "update_available": false,
            "channel": "stable",
        }
    })))
}

pub async fn sys_logs(
    State(_state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_user(&user)?;
    Ok(Json(
        json!({ "success": true, "data": crate::logging::recent_lines(100) }),
    ))
}

/// Kept for API symmetry with CasaOS: kills the service (admin only).
pub async fn sys_stop(
    State(state): State<AppState>,
    user: axum::Extension<Option<AuthedUser>>,
) -> ApiResult<Json<serde_json::Value>> {
    require_admin(&user)?;
    let _ = state.event_tx.send(crate::notify::Event {
        kind: "system".into(),
        message: "shutdown requested".into(),
        data: None,
    });
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        tracing::warn!("shutdown requested via API");
        std::process::exit(0);
    });
    Ok(Json(json!({ "success": true, "message": "shutting down" })))
}
