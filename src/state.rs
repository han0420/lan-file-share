use crate::config::Config;
use crate::error::{AppError, AppResult};
use crate::model::Member;
use base64::Engine;
use dashmap::DashMap;
use rand::RngCore;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::sync::broadcast;

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn digest_hex(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn same_hash_hex(one: &str, two: &str) -> bool {
    match (hex::decode(one), hex::decode(two)) {
        (Ok(a), Ok(b)) if a.len() == b.len() => bool::from(a.ct_eq(&b)),
        _ => false,
    }
}

pub fn random_secret(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

pub fn invite_looks_valid(code: &str) -> bool {
    if code.len() == 12
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return true;
    }
    if let Some(rest) = code.strip_prefix("i.") {
        if let Some((id, suffix)) = rest.split_once('.') {
            return id.len() == 36
                && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
                && suffix.len() == 43
                && suffix
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        }
    }
    false
}

pub fn safe_filename(value: &str) -> Option<String> {
    let name = value.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(|c| c.is_control() || c == '\u{7f}')
    {
        return None;
    }
    Some(name.to_string())
}

pub fn percent_encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn content_disposition(file_name: &str) -> String {
    let fallback: String = file_name
        .chars()
        .map(|c| {
            if (' '..='~').contains(&c) && !matches!(c, '"' | '\\' | ';') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{fallback}\"; filename*=UTF-8''{}",
        percent_encode_component(file_name)
    )
}

async fn load_or_create_key(
    path: &Path,
    env: Option<&str>,
    prefix: &str,
    what: &str,
) -> AppResult<String> {
    let key = if let Some(value) = env {
        value.to_string()
    } else {
        match tokio::fs::read_to_string(path).await {
            Ok(text) => text.trim().to_string(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let generated = format!("{prefix}{}", random_secret(32));
                let mut options = tokio::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                options.mode(0o600);
                match options.open(path).await {
                    Ok(mut file) => {
                        use tokio::io::AsyncWriteExt;
                        file.write_all(format!("{generated}\n").as_bytes()).await?;
                        generated
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        tokio::fs::read_to_string(path).await?.trim().to_string()
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
    };
    if key.len() < 32 || key.chars().any(char::is_whitespace) {
        return Err(AppError::internal(format!(
            "{what}须为至少 32 位的无空格字符串。"
        )));
    }
    Ok(key)
}

#[derive(Clone, Debug)]
pub struct RateBucket {
    pub count: u32,
    pub reset_at: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct PresenceEntry {
    pub last_seen_ms: i64,
    pub last_poll_ms: Option<i64>,
    pub connections: usize,
}

pub struct AppState {
    pub cfg: Config,
    pub db: SqlitePool,
    pub admin_key: String,
    pub admin_hash: String,
    pub download_key: String,
    pub guide: &'static str,
    pub collab_guide: &'static str,
    rate: DashMap<String, RateBucket>,
    presence: DashMap<String, PresenceEntry>,
    events: DashMap<String, broadcast::Sender<Value>>,
    locks: DashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

impl AppState {
    pub async fn new(cfg: Config) -> AppResult<Arc<Self>> {
        for dir in [
            &cfg.data_dir,
            &cfg.shared_dir,
            &cfg.inbox_dir,
            &cfg.blobs_dir,
            &cfg.tmp_dir,
        ] {
            tokio::fs::create_dir_all(dir).await?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                tokio::fs::set_permissions(&cfg.data_dir, std::fs::Permissions::from_mode(0o700))
                    .await;
            let _ =
                tokio::fs::set_permissions(&cfg.blobs_dir, std::fs::Permissions::from_mode(0o700))
                    .await;
            let _ =
                tokio::fs::set_permissions(&cfg.tmp_dir, std::fs::Permissions::from_mode(0o700))
                    .await;
        }
        let admin_key = load_or_create_key(
            &cfg.admin_key_path,
            cfg.admin_key_env.as_deref(),
            "admin-",
            "管理密钥",
        )
        .await?;
        let download_key = load_or_create_key(
            &cfg.download_key_path,
            cfg.download_key_env.as_deref(),
            "dl-",
            "下载签名密钥",
        )
        .await?;
        let admin_hash = digest_hex(&admin_key);
        let options =
            SqliteConnectOptions::from_str(&format!("sqlite://{}", cfg.db_path.display()))
                .unwrap_or_else(|_| SqliteConnectOptions::new().filename(&cfg.db_path))
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(5));
        let db = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(options)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0001_init.sql"))
            .execute(&db)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0002_relay.sql"))
            .execute(&db)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0003_checklist.sql"))
            .execute(&db)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0004_collab_dependencies.sql"))
            .execute(&db)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0005_collab_checklist.sql"))
            .execute(&db)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0006_collab_round_compare.sql"))
            .execute(&db)
            .await?;
        ensure_task_event_meta(&db).await?;
        ensure_work_relay_columns(&db).await?;
        ensure_file_source_column(&db).await?;
        Ok(Arc::new(Self {
            cfg,
            db,
            admin_key,
            admin_hash,
            download_key,
            guide: include_str!("../public/agent-doc.md"),
            collab_guide: include_str!("../public/agent-collab-doc.md"),
            rate: DashMap::new(),
            presence: DashMap::new(),
            events: DashMap::new(),
            locks: DashMap::new(),
        }))
    }

    pub async fn lock_work(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let mutex = self
            .locks
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        mutex.lock_owned().await
    }

    pub fn check_rate(
        &self,
        scope: &str,
        peer_ip: &str,
        limit: u32,
        window: Duration,
    ) -> AppResult<()> {
        let key = format!("{scope}:{peer_ip}");
        let now = Instant::now();
        let retry = {
            let mut bucket = self.rate.entry(key).or_insert_with(|| RateBucket {
                count: 0,
                reset_at: now + window,
            });
            if bucket.reset_at <= now {
                bucket.count = 0;
                bucket.reset_at = now + window;
            }
            bucket.count += 1;
            if bucket.count > limit {
                Some(
                    bucket
                        .reset_at
                        .saturating_duration_since(now)
                        .as_secs()
                        .max(1),
                )
            } else {
                None
            }
        };
        if let Some(retry) = retry {
            return Err(AppError::too_many_requests(
                "请求过于频繁，请稍后再试。",
                retry,
            ));
        }
        if self.rate.len() > 2000 {
            let stale: Vec<String> = self
                .rate
                .iter()
                .filter(|entry| entry.value().reset_at <= now)
                .map(|entry| entry.key().clone())
                .collect();
            for key in stale {
                self.rate.remove(&key);
            }
        }
        Ok(())
    }

    pub fn presence_last_seen_ms(&self, work_id: &str, member_id: &str) -> Option<i64> {
        self.presence
            .get(&format!("{work_id}:{member_id}"))
            .map(|entry| entry.last_seen_ms)
    }

    pub fn presence_state(
        &self,
        work_id: &str,
        member_id: &str,
    ) -> (bool, Option<String>, Option<String>) {
        let key = format!("{work_id}:{member_id}");
        let iso = |value: i64| {
            if value > 0 {
                chrono::DateTime::<chrono::Utc>::from_timestamp_millis(value)
                    .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            } else {
                None
            }
        };
        match self.presence.get(&key) {
            Some(entry) => {
                let online = entry.connections > 0
                    || now_ms() - entry.last_seen_ms <= self.cfg.presence_ttl_ms;
                (
                    online,
                    iso(entry.last_seen_ms),
                    entry.last_poll_ms.and_then(iso),
                )
            }
            None => (false, None, None),
        }
    }

    pub fn touch_presence(&self, work_id: &str, member_id: &str, delta: i64) -> bool {
        let key = format!("{work_id}:{member_id}");
        let before = self.presence_state(work_id, member_id).0;
        let mut entry = self.presence.entry(key).or_default();
        entry.last_seen_ms = now_ms();
        entry.connections = (entry.connections as i64 + delta).max(0) as usize;
        let now_online =
            entry.connections > 0 || now_ms() - entry.last_seen_ms <= self.cfg.presence_ttl_ms;
        before != now_online
    }

    pub fn mark_poll(&self, work_id: &str, member_id: &str) {
        let key = format!("{work_id}:{member_id}");
        let now = now_ms();
        let mut entry = self.presence.entry(key).or_default();
        if entry.last_seen_ms == 0 {
            entry.last_seen_ms = now;
        }
        entry.last_poll_ms = Some(now);
    }

    pub fn remove_presence(&self, work_id: &str, member_id: &str) {
        self.presence.remove(&format!("{work_id}:{member_id}"));
    }

    pub fn notify_work(&self, work_id: &str, mut payload: Value) {
        if let Some(obj) = payload.as_object_mut() {
            obj.entry("workId".to_string())
                .or_insert_with(|| Value::String(work_id.to_string()));
            obj.entry("updatedAt".to_string())
                .or_insert_with(|| Value::String(now_iso()));
        }
        if let Some(sender) = self.events.get(work_id) {
            let _ = sender.send(payload);
        }
    }

    pub fn subscribe_work(&self, work_id: &str) -> broadcast::Receiver<Value> {
        let sender = self
            .events
            .entry(work_id.to_string())
            .or_insert_with(|| broadcast::channel(64).0);
        sender.subscribe()
    }
}

async fn ensure_column(
    pool: &SqlitePool,
    table: &str,
    column: &str,
    definition: &str,
) -> AppResult<()> {
    let rows = sqlx::query(&format!("PRAGMA table_info({table})"))
        .fetch_all(pool)
        .await?;
    let existing = rows
        .iter()
        .filter_map(|row| row.try_get::<String, _>("name").ok())
        .any(|name| name == column);
    if !existing {
        sqlx::query(&format!(
            "ALTER TABLE {table} ADD COLUMN {column} {definition}"
        ))
        .execute(pool)
        .await?;
    }
    Ok(())
}

async fn ensure_task_event_meta(pool: &SqlitePool) -> AppResult<()> {
    ensure_column(pool, "task_events", "meta", "TEXT").await
}

async fn ensure_work_relay_columns(pool: &SqlitePool) -> AppResult<()> {
    for (column, definition) in [
        ("relay_default", "INTEGER NOT NULL DEFAULT 0"),
        ("relay_window_minutes", "INTEGER NOT NULL DEFAULT 300"),
        (
            "relay_checkpoint_interval_min",
            "INTEGER NOT NULL DEFAULT 25",
        ),
        ("relay_lease_minutes", "INTEGER NOT NULL DEFAULT 30"),
        ("mode", "TEXT NOT NULL DEFAULT 'collab'"),
        ("long_task_id", "TEXT"),
    ] {
        ensure_column(pool, "works", column, definition).await?;
    }
    Ok(())
}

async fn ensure_file_source_column(pool: &SqlitePool) -> AppResult<()> {
    ensure_column(pool, "files", "source_name", "TEXT").await
}

pub fn member_by_token_hash(work: &crate::model::Work, token_hash_hex: &str) -> Option<Member> {
    work.seats
        .iter()
        .filter_map(|seat| seat.member.as_ref())
        .find(|member| same_hash_hex(&member.token_hash, token_hash_hex))
        .cloned()
}
