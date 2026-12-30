use crate::config::Config;
use crate::state::AppState;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

async fn hash_file(source: &Path) -> Result<(u64, String)> {
    let mut input = tokio::fs::File::open(source).await?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        total += read as u64;
        hasher.update(&buffer[..read]);
    }
    Ok((total, hex::encode(hasher.finalize())))
}

pub async fn run_migrate(source: PathBuf) -> Result<()> {
    let cfg = Config::from_env();
    let source_dir = if source.join("works").is_dir() {
        source.clone()
    } else if source.join("data").join("works").is_dir() {
        source.join("data")
    } else {
        bail!("源目录中没有 works 目录：{}", source.display());
    };
    if cfg.db_path.exists() {
        bail!(
            "目标数据库已存在：{}；请先备份并移到新目录或设置新的 LAN_FILE_SHARE_HOME",
            cfg.db_path.display()
        );
    }
    tokio::fs::create_dir_all(&cfg.data_dir).await?;
    // Preserve keys so existing admin key / agent tokens remain valid.
    for name in ["agent-admin.key", "agent-download.key"] {
        let from = source_dir.join(name);
        let to = cfg.data_dir.join(name);
        if from.exists() && !to.exists() {
            tokio::fs::copy(&from, &to)
                .await
                .with_context(|| format!("copy {name}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ =
                    tokio::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600)).await;
            }
        }
    }
    let state = AppState::new(cfg.clone())
        .await
        .map_err(|error| anyhow!(error.message))?;
    let mut summary = serde_json::json!({ "works": 0, "seats": 0, "tasks": 0, "events": 0, "files": 0, "chat": 0, "texts": 0, "audit": 0, "invitations": 0 });

    let works_dir = source_dir.join("works");
    let mut work_entries = tokio::fs::read_dir(&works_dir).await?;
    let mut work_dirs = Vec::new();
    while let Some(entry) = work_entries.next_entry().await? {
        if entry.file_type().await?.is_dir() {
            work_dirs.push(entry.path());
        }
    }
    work_dirs.sort();
    for work_dir in work_dirs {
        let work_json_path = work_dir.join("work.json");
        if !work_json_path.exists() {
            continue;
        }
        let raw = tokio::fs::read_to_string(&work_json_path).await?;
        let work: Value = serde_json::from_str(&raw)
            .with_context(|| format!("parse {}", work_json_path.display()))?;
        let work_id = work
            .get("id")
            .and_then(Value::as_str)
            .or_else(|| work_dir.file_name().and_then(|n| n.to_str()))
            .ok_or_else(|| anyhow!("work missing id"))?
            .to_string();
        let name = work
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let brief = work
            .get("brief")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let archived = work
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let created_at = work
            .get("createdAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let updated_at = work
            .get("updatedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let brief_updated_at = work
            .get("briefUpdatedAt")
            .and_then(Value::as_str)
            .map(str::to_string);
        let brief_updated_by = work
            .get("briefUpdatedBy")
            .filter(|v| !v.is_null())
            .map(|v| v.to_string());
        sqlx::query("INSERT INTO works (id, name, brief, archived, brief_updated_at, brief_updated_by, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&work_id).bind(&name).bind(&brief).bind(if archived { 1 } else { 0 })
            .bind(&brief_updated_at).bind(&brief_updated_by).bind(&created_at).bind(&updated_at)
            .execute(&state.db).await?;
        summary["works"] = (summary["works"].as_i64().unwrap_or(0) + 1).into();

        if let Some(seats) = work.get("seats").and_then(Value::as_array) {
            for seat in seats {
                let seat_id = seat
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let role = seat
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let label = seat
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let member = seat
                    .get("member")
                    .filter(|v| !v.is_null())
                    .map(|v| v.to_string());
                sqlx::query(
                    "INSERT INTO seats (work_id, id, role, label, member) VALUES (?, ?, ?, ?, ?)",
                )
                .bind(&work_id)
                .bind(&seat_id)
                .bind(&role)
                .bind(&label)
                .bind(&member)
                .execute(&state.db)
                .await?;
                summary["seats"] = (summary["seats"].as_i64().unwrap_or(0) + 1).into();
            }
        }
        if let Some(invitations) = work.get("invitations").and_then(Value::as_array) {
            for invite in invitations {
                let hash = invite
                    .get("hash")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let seat_id = invite
                    .get("seatId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let expires_at = invite
                    .get("expiresAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if hash.is_empty() {
                    continue;
                }
                let _ = sqlx::query("INSERT OR IGNORE INTO invitations (hash, work_id, seat_id, expires_at) VALUES (?, ?, ?, ?)")
                    .bind(&hash).bind(&work_id).bind(&seat_id).bind(&expires_at).execute(&state.db).await;
                summary["invitations"] = (summary["invitations"].as_i64().unwrap_or(0) + 1).into();
            }
        }
        if let Some(tasks) = work.get("tasks").and_then(Value::as_array) {
            for task in tasks {
                let task_id = task
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if task_id.is_empty() {
                    continue;
                }
                let reviewers = task
                    .get("reviewers")
                    .cloned()
                    .unwrap_or(Value::Array(vec![]))
                    .to_string();
                let mut events: Vec<Value> = Vec::new();
                if let Some(inline) = task.get("events").and_then(Value::as_array) {
                    events.extend(inline.iter().cloned());
                }
                let event_path = work_dir.join("events").join(format!("{task_id}.jsonl"));
                if events.is_empty() && event_path.exists() {
                    let text = tokio::fs::read_to_string(&event_path).await?;
                    for line in text.lines().filter(|line| !line.trim().is_empty()) {
                        if let Ok(value) = serde_json::from_str::<Value>(line) {
                            events.push(value);
                        }
                    }
                }
                let event_count = task
                    .get("eventCount")
                    .and_then(Value::as_i64)
                    .unwrap_or(events.len() as i64)
                    .max(events.len() as i64);
                sqlx::query("INSERT INTO tasks (id, work_id, title, detail, priority, owner, reviewers, requester, requester_id, status, round, paused_from, created_at, updated_at, event_count) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                    .bind(&task_id).bind(&work_id)
                    .bind(task.get("title").and_then(Value::as_str).unwrap_or(""))
                    .bind(task.get("detail").and_then(Value::as_str).unwrap_or(""))
                    .bind(task.get("priority").and_then(Value::as_str).unwrap_or("normal"))
                    .bind(task.get("owner").and_then(Value::as_str).unwrap_or("decision"))
                    .bind(&reviewers)
                    .bind(task.get("requester").and_then(Value::as_str).unwrap_or(""))
                    .bind(task.get("requesterId").and_then(Value::as_str).unwrap_or(""))
                    .bind(task.get("status").and_then(Value::as_str).unwrap_or("pending"))
                    .bind(task.get("round").and_then(Value::as_i64).unwrap_or(1))
                    .bind(task.get("pausedFrom").and_then(Value::as_str))
                    .bind(task.get("createdAt").and_then(Value::as_str).unwrap_or(""))
                    .bind(task.get("updatedAt").and_then(Value::as_str).unwrap_or(""))
                    .bind(event_count)
                    .execute(&state.db).await?;
                summary["tasks"] = (summary["tasks"].as_i64().unwrap_or(0) + 1).into();
                for (index, event) in events.iter().enumerate() {
                    let seq = (index + 1) as i64;
                    sqlx::query("INSERT OR IGNORE INTO task_events (id, work_id, task_id, seq, type, member_id, author, role, seat_id, round, text, verdict, from_status, to_status, target, reply_to, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                        .bind(event.get("id").and_then(Value::as_str).unwrap_or(""))
                        .bind(&work_id).bind(&task_id).bind(seq)
                        .bind(event.get("type").and_then(Value::as_str).unwrap_or("note"))
                        .bind(event.get("memberId").and_then(Value::as_str).unwrap_or(""))
                        .bind(event.get("author").and_then(Value::as_str).unwrap_or(""))
                        .bind(event.get("role").and_then(Value::as_str).unwrap_or(""))
                        .bind(event.get("seatId").and_then(Value::as_str).unwrap_or(""))
                        .bind(event.get("round").and_then(Value::as_i64).unwrap_or(1))
                        .bind(event.get("text").and_then(Value::as_str).unwrap_or(""))
                        .bind(event.get("verdict").and_then(Value::as_str))
                        .bind(event.get("from").and_then(Value::as_str))
                        .bind(event.get("to").and_then(Value::as_str))
                        .bind(event.get("target").and_then(Value::as_str))
                        .bind(event.get("replyTo").and_then(Value::as_str))
                        .bind(event.get("createdAt").and_then(Value::as_str).unwrap_or(""))
                        .execute(&state.db).await?;
                    summary["events"] = (summary["events"].as_i64().unwrap_or(0) + 1).into();
                }
            }
        }
        // Work files
        let files_meta_path = work_dir.join("files.json");
        if files_meta_path.exists() {
            let meta: Value =
                serde_json::from_str(&tokio::fs::read_to_string(&files_meta_path).await?)?;
            if let Some(map) = meta.get("files").and_then(Value::as_object) {
                for (file_name, info) in map {
                    let source_file = work_dir.join("files").join(file_name);
                    if !source_file.is_file() {
                        continue;
                    }
                    let (bytes, sha) = hash_file(&source_file).await?;
                    let blob_dir = state.cfg.blobs_dir.join(&sha[..2]);
                    tokio::fs::create_dir_all(&blob_dir).await?;
                    let blob_path = blob_dir.join(&sha);
                    if !blob_path.exists() {
                        tokio::fs::copy(&source_file, &blob_path).await?;
                    }
                    let uploaded_at = info
                        .get("uploadedAt")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let task_id = info
                        .get("taskId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let uploaded_by = info
                        .get("uploadedBy")
                        .filter(|v| !v.is_null())
                        .map(|v| v.to_string());
                    sqlx::query("INSERT OR REPLACE INTO files (work_id, name, sha256, bytes, task_id, uploaded_at, uploaded_by) VALUES (?, ?, ?, ?, ?, ?, ?)")
                        .bind(&work_id).bind(file_name).bind(&sha).bind(bytes as i64).bind(&task_id)
                        .bind(&uploaded_at).bind(&uploaded_by).execute(&state.db).await?;
                    summary["files"] = (summary["files"].as_i64().unwrap_or(0) + 1).into();
                }
            }
        }
        // Chat
        let chat_path = work_dir.join("chat.jsonl");
        if chat_path.exists() {
            let text = tokio::fs::read_to_string(&chat_path).await?;
            let mut seq = 0i64;
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                let Ok(message) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                seq += 1;
                let author = message
                    .get("author")
                    .cloned()
                    .unwrap_or(Value::Null)
                    .to_string();
                let mentions = message
                    .get("mentions")
                    .cloned()
                    .unwrap_or(Value::Array(vec![]))
                    .to_string();
                sqlx::query("INSERT OR IGNORE INTO chat_messages (id, work_id, seq, author, text, mentions, intent, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
                    .bind(message.get("id").and_then(Value::as_str).unwrap_or(""))
                    .bind(&work_id).bind(seq).bind(&author)
                    .bind(message.get("text").and_then(Value::as_str).unwrap_or(""))
                    .bind(&mentions)
                    .bind(message.get("intent").and_then(Value::as_str).unwrap_or("ask"))
                    .bind(message.get("createdAt").and_then(Value::as_str).unwrap_or(""))
                    .execute(&state.db).await?;
                summary["chat"] = (summary["chat"].as_i64().unwrap_or(0) + 1).into();
            }
        }
    }
    // Shared texts
    let texts_path = source_dir.join("shared-texts.json");
    if texts_path.exists() {
        if let Ok(Value::Array(items)) =
            serde_json::from_str::<Value>(&tokio::fs::read_to_string(&texts_path).await?)
        {
            for item in items {
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let text = item
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let created_at = item
                    .get("createdAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() {
                    continue;
                }
                let _ = sqlx::query(
                    "INSERT OR IGNORE INTO shared_texts (id, text, created_at) VALUES (?, ?, ?)",
                )
                .bind(&id)
                .bind(&text)
                .bind(&created_at)
                .execute(&state.db)
                .await;
                summary["texts"] = (summary["texts"].as_i64().unwrap_or(0) + 1).into();
            }
        }
    }
    // Audit log
    let audit_path = source_dir.join("audit.jsonl");
    if audit_path.exists() {
        let text = tokio::fs::read_to_string(&audit_path).await?;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let Ok(record) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let actor = record
                .get("actor")
                .filter(|v| !v.is_null())
                .map(|v| v.to_string());
            let detail = record
                .get("detail")
                .cloned()
                .unwrap_or(Value::Null)
                .to_string();
            let mut detail_obj = record.clone();
            if let Some(obj) = detail_obj.as_object_mut() {
                obj.remove("at");
                obj.remove("action");
                obj.remove("workId");
                obj.remove("actor");
            }
            let _detail = if detail_obj.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                detail
            } else {
                detail_obj.to_string()
            };
            let _ = sqlx::query(
                "INSERT INTO audit_log (at, action, work_id, actor, detail) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(record.get("at").and_then(Value::as_str).unwrap_or(""))
            .bind(record.get("action").and_then(Value::as_str).unwrap_or(""))
            .bind(record.get("workId").and_then(Value::as_str))
            .bind(actor)
            .bind(_detail)
            .execute(&state.db)
            .await;
            summary["audit"] = (summary["audit"].as_i64().unwrap_or(0) + 1).into();
        }
    }
    println!("{}", summary);
    Ok(())
}
