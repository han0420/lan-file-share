use anyhow::{anyhow, Context, Result};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use tokio::io::AsyncReadExt;
use walkdir::WalkDir;

pub fn default_app_dir() -> PathBuf {
    std::env::var("LAN_FILE_SHARE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .canonicalize()
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

async fn hash_file(path: &Path) -> Result<(u64, String)> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        total += read as u64;
        hasher.update(&buffer[..read]);
    }
    Ok((total, hex::encode(hasher.finalize())))
}

pub async fn run_backup(explicit_dir: Option<PathBuf>) -> Result<()> {
    let app_dir = default_app_dir();
    let data_dir = app_dir.join("data");
    let db_path = data_dir.join("state.db");
    let blobs_dir = data_dir.join("blobs");
    let backup_root = explicit_dir
        .or_else(|| std::env::var("BACKUP_DIR").ok().map(PathBuf::from))
        .unwrap_or_else(|| {
            std::env::var("HOME")
                .map(|home| PathBuf::from(home).join(".lan-file-share-backups"))
                .unwrap_or_else(|_| PathBuf::from(".lan-file-share-backups"))
        });
    let keep = std::env::var("BACKUP_KEEP")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(10);
    let stamp = chrono::Utc::now()
        .format("%Y-%m-%dT%H-%M-%S-%3fZ")
        .to_string();
    let target = backup_root.join(format!("backup-{stamp}"));
    let staging = backup_root.join(format!(".staging-{stamp}-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&backup_root).await?;
    tokio::fs::create_dir_all(staging.join("data")).await?;
    let mut created = false;
    let result: Result<()> = async {
        // Consistent SQLite snapshot via VACUUM INTO.
        if db_path.exists() {
            let options = SqliteConnectOptions::from_str(&format!("sqlite://{}", db_path.display()))
                .unwrap_or_else(|_| SqliteConnectOptions::new().filename(&db_path))
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(std::time::Duration::from_secs(5));
            let pool = sqlx::SqlitePool::connect_with(options).await?;
            let snapshot = staging.join("data").join("state.db");
            let escaped = snapshot.to_string_lossy().replace('\'', "''");
            sqlx::query(&format!("VACUUM INTO '{escaped}'")).execute(&pool).await.context("VACUUM INTO failed")?;
            pool.close().await;
        }
        if blobs_dir.exists() {
            copy_dir_recursive(&blobs_dir, &staging.join("data").join("blobs")).await?;
        }
        let mut files = Vec::new();
        let mut total_bytes = 0u64;
        for entry in WalkDir::new(&staging).into_iter().filter_map(|entry| entry.ok()) {
            if !entry.file_type().is_file() { continue; }
            let rel = entry.path().strip_prefix(&staging)?.to_string_lossy().replace('\\', "/");
            if rel == "manifest.json" { continue; }
            let (bytes, sha256) = hash_file(entry.path()).await?;
            total_bytes += bytes;
            files.push(serde_json::json!({ "path": rel, "bytes": bytes, "sha256": sha256 }));
        }
        files.sort_by(|a, b| a["path"].as_str().unwrap_or("").cmp(b["path"].as_str().unwrap_or("")));
        let manifest = serde_json::json!({
            "createdAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "source": app_dir,
            "included": ["data/state.db", "data/blobs"],
            "excluded": ["data/agent-admin.key", "data/agent-download.key", "inbox/", "shared/", "public/", "source"],
            "totals": { "files": files.len(), "bytes": total_bytes },
            "files": files,
        });
        let manifest_text = serde_json::to_string_pretty(&manifest)? + "\n";
        tokio::fs::write(staging.join("manifest.json"), manifest_text).await?;
        tokio::fs::rename(&staging, &target).await?;
        created = true;
        let mut backups: Vec<String> = Vec::new();
        let mut entries = tokio::fs::read_dir(&backup_root).await?;
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("backup-") { backups.push(name); }
        }
        backups.sort();
        backups.reverse();
        for old in backups.iter().skip(keep) {
            let _ = tokio::fs::remove_dir_all(backup_root.join(old)).await;
        }
        println!("{}", serde_json::json!({
            "backup": target,
            "kept": backups.len().min(keep),
            "files": manifest["totals"]["files"],
            "bytes": manifest["totals"]["bytes"],
        }));
        Ok(())
    }.await;
    if !created {
        let _ = tokio::fs::remove_dir_all(&staging).await;
    }
    result.map_err(|error| anyhow!(error))
}

async fn copy_dir_recursive(from: &Path, to: &Path) -> Result<()> {
    tokio::fs::create_dir_all(to).await?;
    let mut stack = vec![(from.to_path_buf(), to.to_path_buf())];
    while let Some((src, dst)) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&src).await?;
        while let Some(entry) = entries.next_entry().await? {
            let target = dst.join(entry.file_name());
            if entry.file_type().await?.is_dir() {
                tokio::fs::create_dir_all(&target).await?;
                stack.push((entry.path(), target));
            } else if entry.file_type().await?.is_file() {
                tokio::fs::copy(entry.path(), target).await?;
            }
        }
    }
    Ok(())
}
