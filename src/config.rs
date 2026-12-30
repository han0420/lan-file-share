use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub app_dir: PathBuf,
    pub data_dir: PathBuf,
    pub shared_dir: PathBuf,
    pub inbox_dir: PathBuf,
    pub blobs_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub db_path: PathBuf,
    pub admin_key_path: PathBuf,
    pub download_key_path: PathBuf,
    pub public_dir: Option<PathBuf>,
    pub port: u16,
    pub host: String,
    pub admin_key_env: Option<String>,
    pub download_key_env: Option<String>,
    pub max_upload_bytes: u64,
    pub max_text_bytes: usize,
    pub max_text_entries: i64,
    pub shared_max_bytes: u64,
    pub shared_max_files: i64,
    pub inbox_max_bytes: u64,
    pub inbox_max_files: i64,
    pub work_file_max_bytes: u64,
    pub work_file_max_count: i64,
    pub presence_ttl_ms: i64,
    pub relay_takeover_grace_ms: i64,
    pub relay_lease_override_ms: Option<i64>,
    pub allow_remote_admin: bool,
    pub rate_limit_anon_max: u32,
    pub rate_limit_admin_max: u32,
    pub rate_limit_upload_max: u32,
    pub public_upload_rate_max: u32,
    pub public_text_rate_max: u32,
    pub invite_lifetime_ms: i64,
    pub file_download_lifetime_ms: i64,
    pub event_cache_max_tasks: usize,
    pub supervision_stall_ms: i64,
    pub supervision_stall_source: String,
}

fn env_positive_u64(name: &str, fallback: u64) -> u64 {
    match std::env::var(name) {
        Ok(value) => match value.trim().parse::<f64>() {
            Ok(parsed) if parsed.is_finite() && parsed > 0.0 => parsed.floor() as u64,
            _ => fallback,
        },
        Err(_) => fallback,
    }
}

pub fn app_dir() -> PathBuf {
    let base = std::env::var_os("LAN_FILE_SHARE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // The portable ZIP keeps the launcher and executable together. A shortcut
            // or terminal may have a completely different working directory.
            #[cfg(windows)]
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent().filter(|dir| dir.join("start.bat").is_file()) {
                    return dir.to_path_buf();
                }
            }
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        });
    #[cfg(windows)]
    return std::path::absolute(&base).unwrap_or(base);
    #[cfg(not(windows))]
    base.canonicalize().unwrap_or(base)
}

impl Config {
    pub fn from_env() -> Self {
        let app_dir = app_dir();
        let data_dir = app_dir.join("data");
        let port = env_positive_u64("PORT", 8766).min(65535) as u16;
        let host = std::env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let public_env = std::env::var("PUBLIC_DIR")
            .ok()
            .filter(|value| !value.is_empty());
        let mut supervision_stall: (i64, String) = (
            30 * 60 * 1000,
            "默认 30 分钟（可用 SUPERVISION_STALL_MS 或 SUPERVISION_STALL_MINUTES 覆盖）".into(),
        );
        if let Ok(raw) = std::env::var("SUPERVISION_STALL_MINUTES") {
            if let Ok(minutes) = raw.trim().parse::<f64>() {
                if minutes.is_finite() && minutes > 0.0 {
                    supervision_stall = (
                        (minutes * 60_000.0).round().max(1.0) as i64,
                        "环境变量 SUPERVISION_STALL_MINUTES".into(),
                    );
                }
            }
        }
        if let Ok(raw) = std::env::var("SUPERVISION_STALL_MS") {
            if let Ok(ms) = raw.trim().parse::<i64>() {
                if ms > 0 {
                    supervision_stall = (ms, "环境变量 SUPERVISION_STALL_MS".into());
                }
            }
        }
        Self {
            shared_dir: app_dir.join("shared"),
            inbox_dir: app_dir.join("inbox"),
            blobs_dir: data_dir.join("blobs"),
            tmp_dir: data_dir.join("tmp"),
            db_path: data_dir.join("state.db"),
            admin_key_path: data_dir.join("agent-admin.key"),
            download_key_path: data_dir.join("agent-download.key"),
            public_dir: public_env.map(PathBuf::from),
            app_dir,
            data_dir,
            port,
            host,
            admin_key_env: std::env::var("AGENT_ADMIN_KEY").ok(),
            download_key_env: std::env::var("AGENT_DOWNLOAD_KEY").ok(),
            max_upload_bytes: env_positive_u64("MAX_UPLOAD_BYTES", 1024 * 1024 * 1024),
            max_text_bytes: env_positive_u64("MAX_TEXT_BYTES", 64 * 1024) as usize,
            max_text_entries: env_positive_u64("MAX_TEXT_ENTRIES", 100) as i64,
            shared_max_bytes: env_positive_u64("SHARED_MAX_BYTES", 10 * 1024 * 1024 * 1024),
            shared_max_files: env_positive_u64("SHARED_MAX_FILES", 1000) as i64,
            inbox_max_bytes: env_positive_u64("INBOX_MAX_BYTES", 5 * 1024 * 1024 * 1024),
            inbox_max_files: env_positive_u64("INBOX_MAX_FILES", 1000) as i64,
            work_file_max_bytes: env_positive_u64("WORK_FILE_MAX_BYTES", 20 * 1024 * 1024 * 1024),
            work_file_max_count: env_positive_u64("WORK_FILE_MAX_COUNT", 5000) as i64,
            presence_ttl_ms: env_positive_u64("PRESENCE_TTL_MS", 120_000) as i64,
            relay_takeover_grace_ms: std::env::var("RELAY_TAKEOVER_GRACE_MS")
                .ok()
                .and_then(|value| value.trim().parse::<i64>().ok())
                .filter(|value| *value >= 0)
                .unwrap_or(5 * 60 * 1000),
            relay_lease_override_ms: std::env::var("RELAY_LEASE_MS")
                .ok()
                .and_then(|value| value.trim().parse::<i64>().ok())
                .filter(|value| *value > 0),
            allow_remote_admin: matches!(
                std::env::var("ALLOW_REMOTE_ADMIN")
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase()
                    .as_str(),
                "1" | "true" | "yes" | "on"
            ),
            rate_limit_anon_max: env_positive_u64("RATE_LIMIT_ANON_MAX", 60) as u32,
            rate_limit_admin_max: env_positive_u64("RATE_LIMIT_ADMIN_MAX", 300) as u32,
            rate_limit_upload_max: env_positive_u64("RATE_LIMIT_UPLOAD_MAX", 300) as u32,
            public_upload_rate_max: env_positive_u64("PUBLIC_UPLOAD_RATE_MAX", 120) as u32,
            public_text_rate_max: env_positive_u64("PUBLIC_TEXT_RATE_MAX", 60) as u32,
            invite_lifetime_ms: env_positive_u64("INVITE_LIFETIME_MS", 60 * 60 * 1000) as i64,
            file_download_lifetime_ms: env_positive_u64("FILE_DOWNLOAD_LIFETIME_MS", 5 * 60 * 1000)
                as i64,
            event_cache_max_tasks: env_positive_u64("EVENT_CACHE_MAX_TASKS", 128) as usize,
            supervision_stall_ms: supervision_stall.0,
            supervision_stall_source: supervision_stall.1,
        }
    }
}
