use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub app: AppSection,
    #[serde(default)]
    pub server: ServerSection,
    #[serde(default)]
    pub security: SecuritySection,
    #[serde(default)]
    pub update: UpdateSection,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppSection {
    pub db_path: Option<String>,
    pub data_path: Option<String>,
    pub log_path: Option<String>,
    pub appstore_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSection {
    pub http_port: u16,
    pub run_mode: String,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            http_port: 8089,
            run_mode: "release".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecuritySection {
    pub allowed_commands: Vec<String>,
    pub session_ttl_hours: u64,
    pub rate_limit_per_minute: u32,
    pub max_request_body_mb: usize,
    pub file_roots: Vec<String>,
    pub write_protected_paths: Vec<String>,
}

impl Default for SecuritySection {
    fn default() -> Self {
        Self {
            allowed_commands: DEFAULT_ALLOWED_COMMANDS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            session_ttl_hours: 24,
            rate_limit_per_minute: 30,
            max_request_body_mb: 512,
            file_roots: vec!["/".to_string()],
            write_protected_paths: DEFAULT_WRITE_PROTECTED
                .iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateSection {
    pub update_api: Option<String>,
    pub channel: String,
}

impl Default for UpdateSection {
    fn default() -> Self {
        Self {
            update_api: None,
            channel: "stable".to_string(),
        }
    }
}

pub const DEFAULT_ALLOWED_COMMANDS: &[&str] = &[
    "ls", "cat", "df", "free", "uname", "uptime", "date", "hostname", "ip", "du", "ps", "id",
    "whoami", "head", "tail", "wc", "find", "grep", "stat", "vmstat", "lscpu",
];

pub const DEFAULT_WRITE_PROTECTED: &[&str] = &[
    "/etc", "/boot", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/proc", "/sys", "/dev",
];

pub const DEFAULT_DB_PATH: &str = "/var/lib/casarust";
pub const DEFAULT_LOG_PATH: &str = "/var/log/casarust";

impl AppConfig {
    pub fn load(path: Option<&str>) -> Result<Self, String> {
        let candidate: PathBuf = match path {
            Some(p) => PathBuf::from(p),
            None => PathBuf::from("/etc/casarust/casarust.conf"),
        };
        if candidate.exists() {
            let raw = std::fs::read_to_string(&candidate)
                .map_err(|e| format!("cannot read {}: {e}", candidate.display()))?;
            let mut cfg: AppConfig = toml::from_str(&raw)
                .map_err(|e| format!("invalid config {}: {e}", candidate.display()))?;
            cfg.fill_defaults();
            return Ok(cfg);
        }
        if path.is_some() {
            return Err(format!("config file not found: {}", candidate.display()));
        }
        let mut cfg = AppConfig::default();
        cfg.fill_defaults();
        Ok(cfg)
    }

    pub fn fill_defaults(&mut self) {
        if self.app.db_path.is_none() {
            self.app.db_path = Some(writable_default(DEFAULT_DB_PATH, "db"));
        }
        if self.app.data_path.is_none() {
            self.app.data_path = Some(writable_default(
                &format!("{}/data", self.app.db_path.clone().unwrap_or_default()),
                "data",
            ));
        }
        if self.app.log_path.is_none() {
            self.app.log_path = Some(writable_default(DEFAULT_LOG_PATH, "log"));
        }
    }

    pub fn db_path(&self) -> PathBuf {
        PathBuf::from(
            self.app
                .db_path
                .clone()
                .unwrap_or_else(|| "casarust-db".to_string()),
        )
    }

    pub fn data_path(&self) -> PathBuf {
        PathBuf::from(
            self.app
                .data_path
                .clone()
                .unwrap_or_else(|| "casarust-data".to_string()),
        )
    }

    pub fn log_path(&self) -> PathBuf {
        PathBuf::from(
            self.app
                .log_path
                .clone()
                .unwrap_or_else(|| "casarust-log".to_string()),
        )
    }
}

fn writable_default(preferred: &str, suffix: &str) -> String {
    let p = PathBuf::from(preferred);
    if p.exists() || std::fs::create_dir_all(&p).is_ok() {
        return preferred.to_string();
    }
    let fallback = PathBuf::from(format!("./casarust-{suffix}"));
    let _ = std::fs::create_dir_all(&fallback);
    fallback.to_string_lossy().into_owned()
}
