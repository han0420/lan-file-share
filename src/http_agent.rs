use crate::checklist;
use crate::collab_checklist;
use crate::db::{
    file_json, load_chat, load_events, load_files, load_task, load_tasks, load_work,
    load_work_strict, public_work_loaded,
};
use crate::error::{AppError, AppResult};
use crate::http_common::{
    created_json, is_admin_request_allowed, json_response, ok_json, parse_query, peer_ip,
    query_first, query_has, read_body_limited, serve_file_response, text_ok,
};
use crate::model::{
    actor_from_member, public_member, role_label, Actor, ChatMessage, Invitation, Member, Seat,
    Work, WorkFile,
};
use crate::relay;
use crate::state::{
    digest_hex, invite_looks_valid, member_by_token_hash, now_iso, now_ms, random_secret,
    safe_filename, same_hash_hex, AppState,
};
use crate::workflow::{
    self, check, content, fields, label_value, make_long_task_seats, make_seats, task_view,
};
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::Response;
use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use unicode_normalization::UnicodeNormalization;

type HmacSha256 = Hmac<Sha256>;
const UPLOAD_HELP: &str = "上传请用 PUT /api/agent/files?name=<编码后的文件名>，Content-Type: application/octet-stream，正文直接发送原始文件字节。请勿用 POST、JSON 或 multipart 表单。";

fn normalized_name(name: &str) -> String {
    name.nfkc().collect::<String>().to_lowercase()
}

fn is_uuid_like(value: &str) -> bool {
    value.len() == 36 && value.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn parse_opt_i64(value: Option<&str>) -> Option<i64> {
    value.and_then(|raw| raw.trim().parse::<i64>().ok())
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer")
        || token.is_empty()
        || token.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(token.to_string())
}

async fn insert_audit(
    state: &AppState,
    action: &str,
    work_id: Option<&str>,
    actor: Option<&Actor>,
    detail: Value,
) {
    let actor_text = actor.and_then(|actor| serde_json::to_string(actor).ok());
    let detail_text = detail.to_string();
    let result = sqlx::query(
        "INSERT INTO audit_log (at, action, work_id, actor, detail) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(now_iso())
    .bind(action)
    .bind(work_id)
    .bind(actor_text)
    .bind(detail_text)
    .execute(&state.db)
    .await;
    if let Err(error) = result {
        tracing::error!("audit write failed: {error}");
    }
}

fn seat_public(seat: &Seat) -> Value {
    json!({ "id": seat.id, "role": seat.role, "label": seat.label, "member": seat.member.as_ref().map(public_member) })
}

fn member_identity(member: &Member) -> Value {
    public_member(member)
}

async fn load_invitation_row(pool: &SqlitePool, hash: &str) -> AppResult<Option<Invitation>> {
    let row =
        sqlx::query("SELECT hash, work_id, seat_id, expires_at FROM invitations WHERE hash = ?")
            .bind(hash)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|row| Invitation {
        hash: row.get("hash"),
        work_id: row.get("work_id"),
        seat_id: row.get("seat_id"),
        expires_at: row.get("expires_at"),
    }))
}

fn invitation_fresh(invite: &Invitation, work: &Work) -> bool {
    if work.archived {
        return false;
    }
    chrono::DateTime::parse_from_rfc3339(&invite.expires_at)
        .map(|dt| dt.with_timezone(&chrono::Utc) > chrono::Utc::now())
        .unwrap_or(false)
}

async fn find_invitation(state: &AppState, code: &str) -> AppResult<Option<(Invitation, Work)>> {
    let Some(invite) = load_invitation_row(&state.db, &digest_hex(code)).await? else {
        return Ok(None);
    };
    let Some(work) = load_work(&state.db, &invite.work_id).await? else {
        return Ok(None);
    };
    Ok(Some((invite, work)))
}

fn available_seats(work: &Work, invite: &Invitation) -> Vec<Value> {
    work.seats
        .iter()
        .filter(|seat| {
            seat.member.is_none()
                && (invite.seat_id.is_none() || invite.seat_id.as_deref() == Some(seat.id.as_str()))
        })
        .map(|seat| json!({ "id": seat.id, "role": seat.role, "label": seat.label }))
        .collect()
}

async fn serves_work_file(
    state: &AppState,
    work_id: &str,
    raw_name: &str,
    method: &Method,
    headers: &HeaderMap,
) -> AppResult<Response> {
    let file_name = safe_filename(raw_name)
        .filter(|name| !name.starts_with(".upload-"))
        .ok_or_else(|| AppError::not_found("没有找到这个 Work 文件。"))?;
    let row = sqlx::query("SELECT sha256 FROM files WHERE work_id = ? AND name = ?")
        .bind(work_id)
        .bind(&file_name)
        .fetch_optional(&state.db)
        .await?;
    let Some(row) = row else {
        return Err(AppError::not_found("没有找到这个 Work 文件。"));
    };
    let sha: String = row.get("sha256");
    let blob = state
        .cfg
        .blobs_dir
        .join(&sha[..2.min(sha.len())])
        .join(&sha);
    if !blob.exists() {
        return Err(AppError::not_found("没有找到这个 Work 文件。"));
    }
    serve_file_response(method, headers, &blob, &file_name).await
}

async fn handle_signed_download(
    state: &Arc<AppState>,
    query: &std::collections::HashMap<String, Vec<String>>,
    method: &Method,
    headers: &HeaderMap,
) -> AppResult<Response> {
    let work_id = query_first(query, "workId").unwrap_or("");
    let name = query_first(query, "name").unwrap_or("");
    let exp = query_first(query, "exp")
        .and_then(|raw| raw.parse::<i64>().ok())
        .unwrap_or(0);
    let provided = query_first(query, "sig").unwrap_or("");
    if !is_uuid_like(work_id) {
        return Err(AppError::not_found("没有找到这个 Work。"));
    }
    if exp <= now_ms() {
        return Err(AppError::unauthorized("下载链接已过期，请重新获取。"));
    }
    let mut mac = HmacSha256::new_from_slice(state.download_key.as_bytes()).expect("hmac");
    mac.update(format!("{work_id}\n{name}\n{exp}").as_bytes());
    let expected = hex::encode(mac.finalize().into_bytes());
    if provided.len() != 64
        || !provided.chars().all(|c| c.is_ascii_hexdigit())
        || !same_hash_hex(&expected, provided)
    {
        return Err(AppError::unauthorized("下载链接无效。"));
    }
    let work = load_work(&state.db, work_id)
        .await?
        .ok_or_else(|| AppError::not_found("没有找到这个 Work。"))?;
    serves_work_file(state, &work.id, name, method, headers).await
}

fn resolve_chat_mentions(
    work: &Work,
    text: &str,
    explicit: Option<&Value>,
) -> AppResult<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    if let Some(value) = explicit {
        let list = value
            .as_array()
            .ok_or_else(|| AppError::bad_request("mentions 必须是席位数组。"))?;
        for item in list {
            let raw = item
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| AppError::bad_request("mentions 必须是席位数组。"))?;
            let seat = work
                .seats
                .iter()
                .find(|seat| seat.id == raw || seat.label == raw)
                .ok_or_else(|| AppError::bad_request(format!("被提及的席位不存在：{raw}")))?;
            if !found.contains(&seat.id) {
                found.push(seat.id.clone());
            }
        }
    }
    let mut aliases: Vec<(String, String)> = Vec::new();
    let virtual_human = Seat {
        id: "human".into(),
        role: "human".into(),
        label: "人工".into(),
        member: Some(Member {
            id: "admin".into(),
            name: "管理员".into(),
            role: "human".into(),
            seat_id: "human".into(),
            claimed_at: String::new(),
            token_hash: String::new(),
            work_id: None,
        }),
    };
    for seat in work.seats.iter().chain(std::iter::once(&virtual_human)) {
        let mut names: HashSet<String> = HashSet::new();
        names.insert(seat.id.clone());
        names.insert(seat.label.clone());
        names.insert(role_label(&seat.role).to_string());
        if let Some(member) = &seat.member {
            names.insert(member.name.clone());
        }
        for alias in names {
            if !alias.is_empty() {
                aliases.push((alias, seat.id.clone()));
            }
        }
    }
    aliases.sort_by_key(|item| std::cmp::Reverse(item.0.chars().count()));
    let mut remaining = text.to_string();
    for (alias, seat_id) in aliases {
        let token = format!("@{alias}");
        while let Some(index) = remaining.find(&token) {
            if !found.contains(&seat_id) {
                found.push(seat_id.clone());
            }
            let replacement: String = " ".repeat(token.len());
            remaining.replace_range(index..index + token.len(), &replacement);
        }
    }
    Ok(found)
}

async fn issue_invite(
    state: &AppState,
    work: &Work,
    body: &Map<String, Value>,
    now: &str,
) -> AppResult<Value> {
    fields(body, &["seatId"])?;
    let seat_id: Option<String> = match body.get("seatId") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.clone()),
        Some(_) => return Err(AppError::bad_request("席位不存在。")),
    };
    if let Some(ref seat_id) = seat_id {
        check(
            work.seats.iter().any(|seat| &seat.id == seat_id),
            StatusCode::BAD_REQUEST,
            "席位不存在。",
        )?;
    }
    check(
        work.seats.iter().any(|seat| {
            seat.member.is_none()
                && (seat_id.is_none() || seat_id.as_deref() == Some(seat.id.as_str()))
        }),
        StatusCode::CONFLICT,
        "该席位已被认领或没有空位。",
    )?;
    sqlx::query("DELETE FROM invitations WHERE work_id = ? AND (expires_at <= ? OR (? IS NOT NULL AND seat_id = ?))")
        .bind(&work.id).bind(now).bind(&seat_id).bind(&seat_id)
        .execute(&state.db).await?;
    let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invitations WHERE work_id = ?")
        .bind(&work.id)
        .fetch_one(&state.db)
        .await?;
    check(
        pending < 64,
        StatusCode::CONFLICT,
        "待使用的邀请码过多，请稍后再试。",
    )?;
    let mut code = random_secret(9);
    while load_invitation_row(&state.db, &digest_hex(&code))
        .await?
        .is_some()
    {
        code = random_secret(9);
    }
    let expires_ms = now_ms() + state.cfg.invite_lifetime_ms;
    let expires_at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(expires_ms)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(now_iso);
    sqlx::query("INSERT INTO invitations (hash, work_id, seat_id, expires_at) VALUES (?, ?, ?, ?)")
        .bind(digest_hex(&code))
        .bind(&work.id)
        .bind(&seat_id)
        .bind(&expires_at)
        .execute(&state.db)
        .await?;
    Ok(json!({ "invite": code, "seatId": seat_id, "expiresAt": expires_at }))
}

struct SseGuard {
    state: Arc<AppState>,
    work_id: String,
    member_id: String,
    active: bool,
}

impl Drop for SseGuard {
    fn drop(&mut self) {
        if self.active {
            self.state
                .touch_presence(&self.work_id, &self.member_id, -1);
        }
    }
}

fn sse_response(
    state: Arc<AppState>,
    work: &Work,
    actor: &Actor,
    member_id: Option<String>,
) -> Response {
    let rx = state.subscribe_work(&work.id);
    let mut guard = SseGuard {
        state: state.clone(),
        work_id: work.id.clone(),
        member_id: member_id.clone().unwrap_or_default(),
        active: false,
    };
    if actor.role != "admin" {
        if let Some(member_id) = member_id {
            state.touch_presence(&work.id, &member_id, 1);
            guard.member_id = member_id;
            guard.active = true;
        }
    }
    let ready =
        json!({ "workId": work.id, "updatedAt": work.updated_at, "type": "ready" }).to_string();
    let stream = async_stream::stream! {
        let _guard = guard;
        yield Ok::<bytes::Bytes, std::io::Error>(bytes::Bytes::from(format!("event: change\ndata: {ready}\n\n")));
        let mut rx = rx;
        let mut interval = tokio::time::interval(Duration::from_secs(25));
        interval.tick().await;
        loop {
            tokio::select! {
                msg = rx.recv() => match msg {
                    Ok(value) => yield Ok(bytes::Bytes::from(format!("event: change\ndata: {value}\n\n"))),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
                _ = interval.tick() => {
                    yield Ok(bytes::Bytes::from_static(b": ping\n\n"));
                }
            }
        }
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONNECTION, "keep-alive")
        .header("x-content-type-options", "nosniff")
        .body(Body::from_stream(stream))
        .unwrap()
}

async fn public_files(
    state: &AppState,
    work_id: &str,
    filter_task: Option<&str>,
) -> AppResult<(Vec<Value>, i64, i64)> {
    let files = load_files(&state.db, work_id).await?;
    let total_bytes: i64 = files.iter().map(|file| file.bytes).sum();
    let total_count = files.len() as i64;
    let list = files
        .iter()
        .filter(|file| filter_task.is_none() || file.task_id.as_deref() == filter_task)
        .map(|file| file_json(state, file, file.uploaded_by.clone()))
        .collect();
    Ok((list, total_bytes, total_count))
}

// Follow the same sequence as the collision resolver. An unrelated, deliberately
// named "report (2).csv" without a "report.csv" should not match a new upload.
fn upload_names<'a>(files: &'a [WorkFile], name: &str) -> (Vec<&'a WorkFile>, Option<String>) {
    let by_name: std::collections::HashMap<_, _> =
        files.iter().map(|f| (f.name.as_str(), f)).collect();
    let path = std::path::Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let mut prior = Vec::new();
    for i in 1..=10000 {
        let candidate = if i == 1 {
            name.to_owned()
        } else {
            format!("{stem} ({i}){ext}")
        };
        match by_name.get(candidate.as_str()) {
            Some(file) => prior.push(*file),
            None => return (prior, Some(candidate)),
        }
    }
    (prior, None)
}

fn upload_result(state: &AppState, file: &WorkFile, relay_upload: bool) -> Value {
    let mut payload = json!({"file":file_json(state, file, file.uploaded_by.clone())});
    if relay_upload {
        payload["useInAction"] = json!({"files":[file.name]});
        payload["instruction"]=json!("已上传。请在本次进度、完成或交接的 body 中填 files，包含本次 file.name 和本项仍需保留的其他文件名。上传本身不会更新清单。");
    }
    payload
}

async fn handle_upload_work_file(
    state: Arc<AppState>,
    work: Work,
    actor: Actor,
    query: &std::collections::HashMap<String, Vec<String>>,
    headers: &HeaderMap,
    body: Body,
) -> AppResult<Response> {
    check(
        ["decision", "reviewer", "worker", "admin"].contains(&actor.role.as_str()),
        StatusCode::FORBIDDEN,
        "当前角色只能查看和下载 Work 文件。",
    )?;
    check(
        !work.archived,
        StatusCode::CONFLICT,
        "Work 已归档，仅可查看。",
    )?;
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|t| {
            t.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("multipart/form-data")
        })
    {
        return Err(AppError::unsupported_media_type(UPLOAD_HELP));
    }
    let file_name = query_first(query, "name")
        .and_then(safe_filename)
        .filter(|name| !name.starts_with(".upload-"))
        .ok_or_else(|| AppError::bad_request("文件名无效。"))?;
    let task_id = query_first(query, "taskId").map(str::to_string);
    if let Some(task_id) = &task_id {
        check(
            load_task(&state.db, &work.id, task_id).await?.is_some(),
            StatusCode::NOT_FOUND,
            "当前 Work 中没有这个任务。",
        )?;
    }
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|v| v > state.cfg.max_upload_bytes) {
        return Err(AppError::payload_too_large(format!(
            "单个文件不能超过 {}。",
            crate::http_common::format_size(state.cfg.max_upload_bytes)
        )));
    }
    let existing = load_files(&state.db, &work.id).await?;
    let used_bytes: u64 = existing.iter().map(|f| f.bytes as u64).sum();
    let relay_upload = work.is_long_task() && actor.role == "worker";
    let same_source = |f: &&WorkFile| {
        relay_upload
            && f.task_id == task_id
            && f.uploaded_by
                .as_ref()
                .is_some_and(|by| by["id"] == actor.id)
    };
    // An exact retry can still succeed when the first upload consumed the
    // remaining quota. Recheck content, ownership and usage under the work lock.
    let retry_bytes = if relay_upload {
        upload_names(&existing, &file_name)
            .0
            .into_iter()
            .filter(same_source)
            .map(|f| f.bytes as u64)
            .filter(|bytes| declared.is_none_or(|n| n == *bytes))
            .max()
    } else {
        None
    };
    if existing.len() as i64 >= state.cfg.work_file_max_count && retry_bytes.is_none() {
        return Err(AppError::conflict(format!(
            "当前 Work 文件数量已达上限（{} 个）。",
            state.cfg.work_file_max_count
        )));
    }
    if used_bytes >= state.cfg.work_file_max_bytes && retry_bytes.is_none() {
        return Err(AppError::payload_too_large(format!(
            "Work 文件容量已满（上限 {}）。",
            crate::http_common::format_size(state.cfg.work_file_max_bytes)
        )));
    }
    let remaining = state
        .cfg
        .work_file_max_bytes
        .saturating_sub(used_bytes)
        .max(retry_bytes.unwrap_or_default());
    if declared.is_some_and(|v| v > remaining) {
        return Err(AppError::payload_too_large(format!(
            "Work 文件容量不足（上限 {}）。",
            crate::http_common::format_size(state.cfg.work_file_max_bytes)
        )));
    }
    let max_bytes = state.cfg.max_upload_bytes;
    let temp_path = state
        .cfg
        .tmp_dir
        .join(format!(".upload-{}", uuid::Uuid::new_v4()));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .await?;
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut stream = body.into_data_stream();
    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(_) => {
                drop(file);
                let _ = tokio::fs::remove_file(&temp_path).await;
                return Err(AppError::bad_request("上传失败，请重试。"));
            }
        };
        received += chunk.len() as u64;
        if received > max_bytes {
            drop(file);
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(AppError::payload_too_large(format!(
                "单个文件不能超过 {}。",
                crate::http_common::format_size(max_bytes)
            )));
        }
        if received > remaining {
            drop(file);
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(AppError::payload_too_large(format!(
                "Work 文件容量不足（上限 {}）。",
                crate::http_common::format_size(state.cfg.work_file_max_bytes)
            )));
        }
        hasher.update(&chunk);
        if file.write_all(&chunk).await.is_err() {
            drop(file);
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(AppError::bad_request("上传失败，请重试。"));
        }
    }
    if file.flush().await.is_err() {
        drop(file);
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(AppError::bad_request("上传失败，请重试。"));
    }
    drop(file);
    let sha = hex::encode(hasher.finalize());
    let blob_dir = state.cfg.blobs_dir.join(&sha[..2]);
    tokio::fs::create_dir_all(&blob_dir).await?;
    let blob_path = blob_dir.join(&sha);
    let blob_created = !blob_path.exists();
    if blob_path.exists() {
        let _ = tokio::fs::remove_file(&temp_path).await;
    } else if tokio::fs::rename(&temp_path, &blob_path).await.is_err() {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(AppError::bad_request("上传失败，请重试。"));
    }
    let cleanup_blob = |state: &Arc<AppState>, sha: &str, blob_exists: bool, created: bool| {
        let state = state.clone();
        let sha = sha.to_string();
        async move {
            if created && blob_exists {
                let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM files WHERE sha256 = ?")
                    .bind(&sha)
                    .fetch_one(&state.db)
                    .await
                    .unwrap_or(1);
                if count == 0 {
                    let _ = tokio::fs::remove_file(state.cfg.blobs_dir.join(&sha[..2]).join(&sha))
                        .await;
                }
            }
        }
    };
    let _guard = state.lock_work(&work.id).await;
    let latest_work = load_work_strict(&state, &work.id).await?;
    if let Err(error) = ensure_current_member(&latest_work, &actor) {
        cleanup_blob(&state, &sha, blob_created, blob_created).await;
        return Err(error);
    }
    if latest_work.archived {
        let _ = cleanup_blob(&state, &sha, blob_created, blob_created).await;
        return Err(AppError::conflict("Work 已归档，仅可查看。"));
    }
    let latest_files = load_files(&state.db, &work.id).await?;
    let (prior, final_name) = upload_names(&latest_files, &file_name);
    if let Some(previous) = prior
        .into_iter()
        .filter(same_source)
        .find(|file| file.sha256 == sha && file.bytes == received as i64)
    {
        let mut response = upload_result(&state, previous, true);
        response["replayed"] = json!(true);
        return Ok(ok_json(response));
    }
    if latest_files.len() as i64 >= state.cfg.work_file_max_count {
        cleanup_blob(&state, &sha, blob_created, blob_created).await;
        return Err(AppError::conflict(format!(
            "当前 Work 文件数量已达上限（{} 个）。",
            state.cfg.work_file_max_count
        )));
    }
    let bytes: u64 = latest_files.iter().map(|f| f.bytes as u64).sum();
    if bytes + received > state.cfg.work_file_max_bytes {
        cleanup_blob(&state, &sha, blob_created, blob_created).await;
        return Err(AppError::payload_too_large(format!(
            "Work 文件容量不足（上限 {}）。",
            crate::http_common::format_size(state.cfg.work_file_max_bytes)
        )));
    }
    let Some(final_name) = final_name else {
        cleanup_blob(&state, &sha, blob_created, blob_created).await;
        return Err(AppError::internal("Could not create a unique filename."));
    };
    let now = now_iso();
    let mut tx = state.db.begin().await?;
    let file = WorkFile {
        work_id: work.id.clone(),
        name: final_name.clone(),
        sha256: sha.clone(),
        bytes: received as i64,
        task_id: task_id.clone(),
        uploaded_at: now.clone(),
        uploaded_by: Some(serde_json::to_value(&actor).unwrap_or(Value::Null)),
        source_name: Some(file_name.clone()),
    };
    sqlx::query("INSERT INTO files (work_id, name, sha256, bytes, task_id, uploaded_at, uploaded_by, source_name) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(&work.id).bind(&final_name).bind(&sha).bind(received as i64).bind(&task_id).bind(&now)
        .bind(file.uploaded_by.as_ref().map(|v| v.to_string()))
        .bind(&file_name)
        .execute(&mut *tx).await?;
    sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&work.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    insert_audit(
        &state,
        "file.upload",
        Some(&work.id),
        Some(&actor),
        json!({ "fileName": final_name, "sourceName": file_name, "taskId": task_id, "bytes": received }),
    )
    .await;
    state.notify_work(&work.id, json!({ "type": "files", "updatedAt": now }));
    Ok(created_json(upload_result(&state, &file, relay_upload)))
}

async fn handle_task_compare(
    state: &AppState,
    work: &Work,
    query: &std::collections::HashMap<String, Vec<String>>,
) -> AppResult<Response> {
    let task_id = query_first(query, "id")
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| AppError::bad_request("请提供任务 id。"))?;
    let task = load_task(&state.db, &work.id, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
    let from = crate::collab_rounds::parse_round(
        query_first(query, "fromRound").or_else(|| query_first(query, "from")),
    )?;
    let to = crate::collab_rounds::parse_round(
        query_first(query, "toRound").or_else(|| query_first(query, "to")),
    )?;
    let comparison = crate::collab_rounds::compare(state, work, &task, from, to).await?;
    Ok(ok_json(comparison))
}

async fn handle_tasks_get(
    state: &AppState,
    work: &Work,
    actor: &Actor,
    query: &std::collections::HashMap<String, Vec<String>>,
) -> AppResult<Response> {
    if query_has(query, "id") {
        let task_id = query_first(query, "id").unwrap_or("");
        let task = load_task(&state.db, &work.id, task_id)
            .await?
            .ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
        let events = load_events(&state.db, &task.id).await?;
        let (all_files, _, _) = public_files(
            state,
            &work.id,
            (!work.is_long_task()).then_some(task.id.as_str()),
        )
        .await?;
        let mut view = if work.is_long_task() {
            workflow::task_view(&task, &events, actor, work.archived, false, true)
        } else {
            let ctx = workflow::load_collab_context(state, work).await?;
            workflow::task_view_ctx(
                &task,
                &events,
                actor,
                work.archived,
                false,
                false,
                Some(&ctx),
            )
        };
        if work.is_long_task() {
            if let Some(relay_ctx) = relay::load_ctx(&state.db, &task.id).await? {
                checklist::attach(state, work, &task, &events, &relay_ctx, actor, &mut view)
                    .await?;
            }
        }
        let total = events.len() as i64;
        if query_has(query, "tail") || query_has(query, "from") || query_has(query, "limit") {
            let raw_tail = parse_opt_i64(query_first(query, "tail"));
            let raw_from = parse_opt_i64(query_first(query, "from")).unwrap_or(0);
            let raw_limit = parse_opt_i64(query_first(query, "limit")).unwrap_or(40);
            let (from, limit) = match raw_tail {
                Some(tail) if tail > 0 => {
                    let limit = tail.min(200);
                    (0.max(total - limit), limit)
                }
                _ => {
                    let from = raw_from.clamp(0, total);
                    let limit = if raw_limit > 0 {
                        raw_limit.min(200)
                    } else {
                        40
                    };
                    (from, limit)
                }
            };
            let slice: Vec<Value> = events
                .iter()
                .skip(from as usize)
                .take(limit as usize)
                .map(|event| serde_json::to_value(event).unwrap_or(Value::Null))
                .collect();
            if let Some(obj) = view.as_object_mut() {
                obj.insert("events".into(), Value::Array(slice));
                obj.insert("eventStart".into(), json!(from));
                obj.insert("eventCount".into(), json!(total));
                obj.insert("hasMore".into(), json!(from > 0));
                obj.insert("files".into(), Value::Array(all_files));
            }
        } else if let Some(obj) = view.as_object_mut() {
            obj.insert("eventStart".into(), json!(0));
            obj.insert("eventCount".into(), json!(total));
            obj.insert("hasMore".into(), json!(false));
            obj.insert("files".into(), Value::Array(all_files));
        }
        collab_checklist::attach(state, work, &task, &events, &mut view).await?;
        return Ok(ok_json(json!({ "task": view })));
    }
    let collab_ctx = if work.is_long_task() {
        None
    } else {
        Some(workflow::load_collab_context(state, work).await?)
    };
    let tasks = if let Some(ctx) = &collab_ctx {
        ctx.ordered_tasks()
    } else {
        load_tasks(&state.db, &work.id).await?
    };
    let files = load_files(&state.db, &work.id).await?;
    let mut counts: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for file in &files {
        if let Some(task_id) = &file.task_id {
            *counts.entry(task_id.clone()).or_default() += 1;
        }
    }
    let mut list = Vec::with_capacity(tasks.len());
    let relay_map = if work.is_long_task() {
        relay::load_relay_map(&state.db, &work.id).await?
    } else {
        std::collections::HashMap::new()
    };
    for task in &tasks {
        let events = load_events(&state.db, &task.id).await?;
        let mut view = workflow::task_view_ctx(
            task,
            &events,
            actor,
            work.archived,
            true,
            work.is_long_task(),
            collab_ctx.as_ref(),
        );
        if let Some(obj) = view.as_object_mut() {
            obj.insert(
                "fileCount".into(),
                json!(if work.is_long_task() {
                    files.len() as i64
                } else {
                    counts.get(&task.id).copied().unwrap_or(0)
                }),
            );
        }
        if let Some(ctx) = relay_map.get(&task.id) {
            checklist::attach(state, work, task, &events, ctx, actor, &mut view).await?;
        }
        collab_checklist::attach(state, work, task, &events, &mut view).await?;
        list.push(view);
    }
    Ok(ok_json(json!({ "tasks": list })))
}

async fn get_work_files(
    state: &AppState,
    work: &Work,
    query: &std::collections::HashMap<String, Vec<String>>,
) -> AppResult<Response> {
    let filter_task = query_first(query, "taskId").map(str::to_string);
    if let Some(task_id) = &filter_task {
        check(
            load_task(&state.db, &work.id, task_id).await?.is_some(),
            StatusCode::NOT_FOUND,
            "当前 Work 中没有这个任务。",
        )?;
    }
    let (files, bytes, count) = public_files(state, &work.id, filter_task.as_deref()).await?;
    Ok(ok_json(json!({
        "files": files,
        "usage": { "bytes": bytes, "count": count, "maxBytes": state.cfg.work_file_max_bytes, "maxCount": state.cfg.work_file_max_count }
    })))
}

fn ensure_current_member(work: &Work, actor: &Actor) -> AppResult<()> {
    check(
        actor.role == "admin"
            || work.seats.iter().any(|s| {
                s.id == actor.seat_id && s.member.as_ref().is_some_and(|m| m.id == actor.id)
            }),
        StatusCode::UNAUTHORIZED,
        "身份已被撤销，请联系管理员。",
    )
}

pub async fn agent_dispatch(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    let site_owner = crate::private_site::is_owner(&request);
    let method = request.method().clone();
    let uri = request.uri().clone();
    let path = uri.path().to_string();
    let query = parse_query(uri.query());
    let headers = request.headers().clone();
    let mut body_slot = Some(request.into_body());

    let doc = path == "/agent/doc";
    let route = if doc {
        "doc".to_string()
    } else {
        path.strip_prefix("/api/agent/").unwrap_or("").to_string()
    };
    let peer = peer_ip(addr);

    if method == Method::POST && ["invitations/preview", "claim"].contains(&route.as_str()) {
        state.check_rate(
            "invite",
            &peer,
            state.cfg.rate_limit_anon_max,
            Duration::from_secs(60),
        )?;
    } else if method == Method::PUT && route == "files" {
        state.check_rate(
            "upload",
            &peer,
            state.cfg.rate_limit_upload_max,
            Duration::from_secs(60),
        )?;
    } else if method == Method::DELETE && route == "files" {
        state.check_rate(
            "delete",
            &peer,
            state.cfg.rate_limit_admin_max,
            Duration::from_secs(60),
        )?;
    } else if method == Method::POST
        && ["works", "works/update", "invitations", "revoke"].contains(&route.as_str())
    {
        state.check_rate(
            "admin",
            &peer,
            state.cfg.rate_limit_admin_max,
            Duration::from_secs(60),
        )?;
    }

    if method == Method::GET && route == "files/download" && query_has(&query, "sig") {
        return handle_signed_download(&state, &query, &method, &headers).await;
    }

    let auth_present = headers.get(header::AUTHORIZATION).is_some();
    if doc
        && method == Method::GET
        && !auth_present
        && !query_has(&query, "taskId")
        && !query_has(&query, "workId")
    {
        return Ok(text_ok(state.guide));
    }
    let joining =
        method == Method::POST && ["invitations/preview", "claim"].contains(&route.as_str());
    if joining {
        check(
            !auth_present,
            StatusCode::FORBIDDEN,
            "已登录的身份不能换席位或进入其他 Work。",
        )?;
    }

    let mut actor: Option<Actor> = None;
    let mut identity: Option<Value> = None;
    let mut token_work: Option<Work> = None;
    let mut work_id_for_member: Option<String> = None;
    let mut presence_member: Option<(String, String)> = None;
    let mut scoped_id: Option<String> = None;

    if !joining {
        let token = bearer_token(&headers).ok_or_else(|| {
            AppError::unauthorized(
                "旧版匿名调用已停用，请先认领身份或使用管理密钥，详见 /agent/doc。",
            )
        })?;
        let hash = digest_hex(&token);
        if same_hash_hex(&hash, &state.admin_hash) {
            check(
                site_owner
                    || is_admin_request_allowed(&headers, addr, state.cfg.allow_remote_admin),
                StatusCode::FORBIDDEN,
                "管理密钥仅允许本机或已放行的局域网管理来源使用。",
            )?;
            actor = Some(Actor::admin());
            identity = Some(serde_json::to_value(Actor::admin()).unwrap_or(Value::Null));
            scoped_id = query_first(&query, "workId").map(str::to_string);
        } else {
            let member_work_id = token
                .split('.')
                .nth(1)
                .map(str::to_string)
                .ok_or_else(|| AppError::unauthorized("身份无效或已撤销，请联系管理员。"))?;
            if let Some(values) = query.get("workId") {
                check(
                    values.iter().all(|value| value == &member_work_id),
                    StatusCode::FORBIDDEN,
                    "当前身份已锁定到所属 Work。",
                )?;
            }
            let work = load_work(&state.db, &member_work_id)
                .await?
                .ok_or_else(|| AppError::unauthorized("身份无效或已撤销，请联系管理员。"))?;
            let member = member_by_token_hash(&work, &hash)
                .ok_or_else(|| AppError::unauthorized("身份无效或已撤销，请联系管理员。"))?;
            let changed = state.touch_presence(&work.id, &member.id, 0);
            if changed {
                state.notify_work(
                    &work.id,
                    json!({ "type": "presence", "updatedAt": now_iso() }),
                );
            }
            actor = Some(actor_from_member(&member));
            identity = Some(member_identity(&member));
            work_id_for_member = Some(work.id.clone());
            scoped_id = Some(work.id.clone());
            presence_member = Some((work.id.clone(), member.id.clone()));
            token_work = Some(work);
        }
    }

    if route == "files" && method == Method::POST {
        let mut response = json_response(
            StatusCode::METHOD_NOT_ALLOWED,
            &json!({"error":UPLOAD_HELP}),
        );
        response.headers_mut().insert(
            header::ALLOW,
            axum::http::HeaderValue::from_static("GET, PUT, DELETE"),
        );
        return Ok(response);
    }
    let mut body_map = Map::new();
    if method == Method::POST {
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        let is_json = content_type.starts_with("application/json")
            && (content_type.len() == 16 || content_type[16..].trim_start().starts_with(';'));
        check(
            is_json,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "请使用 application/json。",
        )?;
        let request_body = body_slot
            .take()
            .ok_or_else(|| AppError::bad_request("请求内容读取失败。"))?;
        let bytes = read_body_limited(request_body, 208 * 1024).await?;
        let parsed: Value = serde_json::from_slice(&bytes)
            .map_err(|_| AppError::bad_request("请求内容不是有效 JSON。"))?;
        body_map = parsed
            .as_object()
            .cloned()
            .ok_or_else(|| AppError::bad_request("请提交 JSON 对象。"))?;
    }

    if joining {
        let invite_code = body_map.get("invite").and_then(Value::as_str).unwrap_or("");
        check(
            invite_looks_valid(invite_code),
            StatusCode::UNAUTHORIZED,
            "邀请码无效或已过期。",
        )?;
        let Some((invite, work)) = find_invitation(&state, invite_code).await? else {
            return Err(AppError::unauthorized("邀请码无效或已过期。"));
        };
        check(
            invitation_fresh(&invite, &work),
            StatusCode::UNAUTHORIZED,
            "邀请码无效、已使用或已过期。",
        )?;
        if route == "invitations/preview" {
            fields(&body_map, &["invite"])?;
            let seats = available_seats(&work, &invite);
            let mut preview = json!({
                "work": { "id":work.id, "name":work.name, "mode":work.mode },
                "seats":seats
            });
            if work.is_long_task() {
                preview["taskId"] = json!(work.long_task_id);
            }
            return Ok(ok_json(preview));
        }
        // claim
        fields(&body_map, &["invite", "name", "seatId", "start"])?;
        let start = match body_map.get("start") {
            None => false,
            Some(Value::Bool(v)) => *v,
            _ => return Err(AppError::bad_request("start 请填写 true 或 false。")),
        };
        let name = label_value(body_map.get("name"), 40, "显示名")?;
        let seat_id = body_map
            .get("seatId")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::bad_request("请选择席位。"))?;
        let _guard = state.lock_work(&work.id).await;
        let current_work = load_work_strict(&state, &work.id).await?;
        let current_invite = load_invitation_row(&state.db, &digest_hex(invite_code))
            .await?
            .ok_or_else(|| AppError::unauthorized("邀请码无效、已使用或已过期。"))?;
        check(
            invitation_fresh(&current_invite, &current_work),
            StatusCode::UNAUTHORIZED,
            "邀请码无效、已使用或已过期。",
        )?;
        let seat_index = current_work
            .seats
            .iter()
            .position(|seat| seat.id == seat_id)
            .ok_or_else(|| AppError::forbidden("该邀请码不允许认领此席位。"))?;
        let seat = current_work.seats[seat_index].clone();
        if let Some(target) = &current_invite.seat_id {
            check(
                target == seat_id,
                StatusCode::FORBIDDEN,
                "该邀请码不允许认领此席位。",
            )?;
        }
        check(
            seat.member.is_none(),
            StatusCode::CONFLICT,
            "此席位已被认领，请重新查看可用席位。",
        )?;
        let mut used_names: HashSet<String> = HashSet::new();
        used_names.insert(normalized_name("管理员"));
        used_names.insert(normalized_name("admin"));
        for other in &current_work.seats {
            if let Some(member) = &other.member {
                used_names.insert(normalized_name(&member.name));
            }
        }
        check(
            !used_names.contains(&normalized_name(&name)),
            StatusCode::CONFLICT,
            "此显示名已被占用。",
        )?;
        let token = format!("a.{}.{}", current_work.id, random_secret(32));
        let now = now_iso();
        let member = Member {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            role: seat.role.clone(),
            seat_id: seat.id.clone(),
            claimed_at: now.clone(),
            token_hash: digest_hex(&token),
            work_id: Some(current_work.id.clone()),
        };
        let member_json = serde_json::to_string(&member)?;
        let joining_actor = actor_from_member(&member);
        let mut updated_work = current_work.clone();
        updated_work.seats[seat_index].member = Some(member.clone());
        updated_work.updated_at = now.clone();
        let initial = if start {
            checklist::initial_execution(&state, &updated_work, &joining_actor).await?
        } else {
            None
        };
        let mut tx = state.db.begin().await?;
        sqlx::query("UPDATE seats SET member = ? WHERE work_id = ? AND id = ?")
            .bind(&member_json)
            .bind(&current_work.id)
            .bind(&seat.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM invitations WHERE hash = ?")
            .bind(&current_invite.hash)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "DELETE FROM invitations WHERE work_id = ? AND (expires_at <= ? OR seat_id = ?)",
        )
        .bind(&current_work.id)
        .bind(&now)
        .bind(&seat.id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(&current_work.id)
            .execute(&mut *tx)
            .await?;
        let assignment = if let Some((task, ctx)) = initial {
            relay::start_claimed_leg(&mut tx, &updated_work, &task, &joining_actor, &ctx, &now)
                .await?;
            Some(format!("{}:1", task.id))
        } else {
            None
        };
        tx.commit().await?;
        insert_audit(
            &state,
            "member.claim",
            Some(&current_work.id),
            Some(&joining_actor),
            json!({ "seatId": seat.id, "started":assignment.is_some() }),
        )
        .await;
        let public = public_work_loaded(&state, &updated_work, None).await?;
        state.notify_work(
            &updated_work.id,
            json!({ "type": "work", "updatedAt": updated_work.updated_at }),
        );
        return Ok(created_json(
            json!({ "token": token, "identity": member_identity(&member), "work": public, "next":"/api/agent/next",
            "started":assignment.is_some(), "assignmentId":assignment,
            "instruction":if assignment.is_some(){"已取得首次执行权。保存 token，立即读取 GET /api/agent/next，核对要求和资料后执行。"}else{"已加入。保存 token，立即读取 GET /api/agent/next，按返回的操作继续。"} }),
        ));
    }

    let actor = actor.ok_or_else(|| AppError::unauthorized("身份无效或已撤销，请联系管理员。"))?;
    let identity = identity.unwrap_or(Value::Null);
    let is_admin = actor.role == "admin";
    if (["works", "invitations", "seats", "revoke"].contains(&route.as_str())
        || method == Method::DELETE)
        && !is_admin
    {
        return Err(AppError::forbidden("仅 Work 管理员可操作。"));
    }

    if route == "supervision" {
        check(
            method == Method::GET,
            StatusCode::METHOD_NOT_ALLOWED,
            "跨 Work 督办汇总仅支持只读 GET。",
        )?;
        check(
            is_admin,
            StatusCode::FORBIDDEN,
            "仅管理员可以查看跨 Work 督办汇总。",
        )?;
        return Ok(ok_json(crate::supervision::build(&state, &query).await?));
    }

    if route == "works" && method == Method::GET {
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM works ORDER BY created_at DESC")
            .fetch_all(&state.db)
            .await?;
        let mut works = Vec::new();
        for id in ids {
            if let Some(work) = load_work(&state.db, &id).await? {
                let mut entry = public_work_loaded(&state, &work, Some("admin")).await?;
                if work.is_long_task() {
                    entry["relaySummary"] = checklist::directory_summary(&state, &work).await?;
                }
                works.push(entry);
            }
        }
        return Ok(ok_json(json!({ "works": works })));
    }
    if route == "works" && method == Method::POST {
        let _create_guard = state.lock_work("__create__").await;
        let name = label_value(body_map.get("name"), 60, "Work 名称")?;
        fields(
            &body_map,
            &[
                "name",
                "brief",
                "reviewers",
                "workers",
                "sources",
                "relay",
                "mode",
            ],
        )?;
        let mode = match body_map.get("mode") {
            None => crate::model::MODE_COLLAB.to_string(),
            Some(Value::String(value))
                if value == crate::model::MODE_COLLAB || value == crate::model::MODE_LONG_TASK =>
            {
                value.clone()
            }
            Some(_) => return Err(AppError::bad_request("Work 模式无效。")),
        };
        let existing_names: Vec<String> = sqlx::query_scalar("SELECT name FROM works")
            .fetch_all(&state.db)
            .await?;
        check(
            !existing_names
                .iter()
                .any(|existing| normalized_name(existing) == normalized_name(&name)),
            StatusCode::CONFLICT,
            "Work 名称已存在。",
        )?;
        let brief = content(&body_map, "brief")?;
        let (seats, relay_settings) = if mode == crate::model::MODE_LONG_TASK {
            let seats = make_long_task_seats(&body_map)?;
            let mut settings = relay::work_relay_settings(
                body_map.get("relay"),
                &crate::model::WorkRelaySettings::default(),
            )?;
            settings.default_on = true;
            (seats, settings)
        } else {
            if body_map.contains_key("relay") {
                return Err(AppError::bad_request(
                    "普通 Work 不支持接力，请新建长任务。",
                ));
            }
            (
                make_seats(&body_map)?,
                crate::model::WorkRelaySettings::default(),
            )
        };
        let now = now_iso();
        let mut work = Work {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.clone(),
            brief: brief.clone(),
            archived: false,
            brief_updated_at: None,
            brief_updated_by: None,
            relay: relay_settings.clone(),
            mode: mode.clone(),
            long_task_id: None,
            created_at: now.clone(),
            updated_at: now.clone(),
            seats: seats.clone(),
        };
        let mut tx = state.db.begin().await?;
        sqlx::query("INSERT INTO works (id, name, brief, archived, relay_default, relay_window_minutes, relay_checkpoint_interval_min, relay_lease_minutes, mode, long_task_id, created_at, updated_at) VALUES (?, ?, ?, 0, ?, ?, ?, ?, ?, NULL, ?, ?)")
            .bind(&work.id).bind(&work.name).bind(&work.brief)
            .bind(if relay_settings.default_on { 1 } else { 0 })
            .bind(relay_settings.window_minutes)
            .bind(relay_settings.checkpoint_interval_min)
            .bind(relay_settings.lease_minutes)
            .bind(&work.mode)
            .bind(&now).bind(&now).execute(&mut *tx).await?;
        for (index, seat) in seats.iter().enumerate() {
            sqlx::query(
                "INSERT INTO seats (work_id, id, role, label, member) VALUES (?, ?, ?, ?, NULL)",
            )
            .bind(&work.id)
            .bind(&seat.id)
            .bind(&seat.role)
            .bind(&seat.label)
            .execute(&mut *tx)
            .await?;
            let _ = index;
        }
        if mode == crate::model::MODE_LONG_TASK {
            let task_body = json!({
                "title": name,
                "detail": brief,
                "owner": "worker-1",
                "reviewers": [],
            });
            let task_map = task_body.as_object().cloned().unwrap_or_default();
            let (task, _) = workflow::create_task(&work, &actor, &task_map, &now, 0)?;
            sqlx::query("INSERT INTO tasks (id, work_id, title, detail, priority, owner, reviewers, requester, requester_id, status, round, paused_from, created_at, updated_at, event_count) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, 0)")
                .bind(&task.id).bind(&task.work_id).bind(&task.title).bind(&task.detail).bind(&task.priority)
                .bind(&task.owner).bind(serde_json::to_string(&task.reviewers)?).bind(&task.requester).bind(&task.requester_id)
                .bind(&task.status).bind(task.round).bind(&task.created_at).bind(&task.updated_at)
                .execute(&mut *tx).await?;
            relay::init_task_relay(&mut tx, &work, &task, &actor, &now).await?;
            sqlx::query("UPDATE works SET long_task_id = ? WHERE id = ?")
                .bind(&task.id)
                .bind(&work.id)
                .execute(&mut *tx)
                .await?;
            work.long_task_id = Some(task.id.clone());
        }
        tx.commit().await?;
        insert_audit(
            &state,
            "work.create",
            Some(&work.id),
            Some(&actor),
            json!({ "name": work.name, "mode": work.mode }),
        )
        .await;
        state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
        let public = public_work_loaded(&state, &work, Some("admin")).await?;
        return Ok(created_json(json!({ "work": public })));
    }
    if route == "me" && method == Method::GET && is_admin && scoped_id.is_none() {
        return Ok(ok_json(json!({ "identity": identity })));
    }
    let work_id = scoped_id
        .clone()
        .or(work_id_for_member)
        .ok_or_else(|| AppError::bad_request("管理操作需指定 workId。"))?;
    let work = match token_work {
        Some(work) if work.id == work_id => work,
        _ => load_work_strict(&state, &work_id).await?,
    };

    if method == Method::GET {
        // Build the instruction, version, permissions and checklist from one consistent state.
        // Never hold the Work lock for SSE or streaming downloads.
        let _read_guard = if work.is_long_task()
            && matches!(
                route.as_str(),
                "next" | "doc" | "tasks" | "tasks/handoff" | "tasks/relay"
            ) {
            Some(state.lock_work(&work.id).await)
        } else {
            None
        };
        let work = if _read_guard.is_some() {
            load_work_strict(&state, &work.id).await?
        } else {
            work
        };
        ensure_current_member(&work, &actor)?;
        if matches!(route.as_str(), "next" | "tasks") {
            if let Some((presence_work_id, member_id)) = &presence_member {
                if presence_work_id == &work.id {
                    state.mark_poll(&work.id, member_id);
                }
            }
        }
        match route.as_str() {
            "next" => return Ok(ok_json(checklist::next(&state, &work, &actor).await?)),
            "me" => {
                let public = public_work_loaded(&state, &work, Some(&actor.role)).await?;
                return Ok(ok_json(
                    json!({ "identity": identity, "work": public, "next":"/api/agent/next" }),
                ));
            }
            "heartbeat" => {
                return Ok(ok_json(
                    json!({ "now": now_iso(), "ttlMs": state.cfg.presence_ttl_ms, "workId": work.id, "seatId": actor.seat_id }),
                ));
            }
            "chat" => {
                let limit = parse_opt_i64(query_first(&query, "limit")).unwrap_or(50);
                let (messages, total) = load_chat(&state.db, &work.id, limit).await?;
                return Ok(ok_json(json!({ "messages": messages, "total": total })));
            }
            "doc" => {
                if work.is_long_task() {
                    if let Some(id) = query_first(&query, "taskId") {
                        check(
                            work.long_task_id.as_deref() == Some(id),
                            StatusCode::NOT_FOUND,
                            "当前 Work 中没有这个任务。",
                        )?;
                    }
                    let snapshot = checklist::next(&state, &work, &actor).await?;
                    return Ok(text_ok(&checklist::doc(&snapshot)));
                }
                let task = if let Some(task_id) = query_first(&query, "taskId") {
                    Some(
                        load_task(&state.db, &work.id, task_id)
                            .await?
                            .ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?,
                    )
                } else {
                    None
                };
                let events = if let Some(task) = &task {
                    Some(load_events(&state.db, &task.id).await?)
                } else {
                    None
                };
                let ctx = workflow::load_collab_context(&state, &work).await?;
                let scope = workflow::scope_text(
                    &work,
                    &actor,
                    task.as_ref(),
                    events.as_deref(),
                    Some(&ctx),
                );
                let checklist_text = if let Some(task) = &task {
                    collab_checklist::prompt_section(
                        &state,
                        &work,
                        task,
                        events.as_deref().unwrap_or(&[]),
                    )
                    .await?
                } else {
                    String::new()
                };
                return Ok(text_ok(&format!(
                    "{scope}{checklist_text}{}",
                    state.collab_guide
                )));
            }
            "events" => {
                let member_id = presence_member
                    .as_ref()
                    .filter(|(wid, _)| wid == &work.id)
                    .map(|(_, mid)| mid.clone());
                return Ok(sse_response(state.clone(), &work, &actor, member_id));
            }
            "tasks" => return handle_tasks_get(&state, &work, &actor, &query).await,
            "tasks/compare" => return handle_task_compare(&state, &work, &query).await,
            "tasks/relay" | "tasks/handoff" => {
                check(
                    work.is_long_task(),
                    StatusCode::CONFLICT,
                    "普通 Work 不支持接力。",
                )?;
                check(
                    work.long_task_id.as_deref() == query_first(&query, "id"),
                    StatusCode::NOT_FOUND,
                    "当前 Work 中没有这个任务。",
                )?;
                let snapshot = checklist::next(&state, &work, &actor).await?;
                if route == "tasks/handoff" {
                    return Ok(text_ok(&checklist::handoff(&snapshot)));
                }
                return Ok(ok_json(json!({"relay":snapshot["relay"]})));
            }
            "files" => return get_work_files(&state, &work, &query).await,
            "files/download" => {
                return serves_work_file(
                    &state,
                    &work.id,
                    query_first(&query, "name").unwrap_or(""),
                    &method,
                    &headers,
                )
                .await;
            }
            _ => return Err(AppError::not_found("接口不存在。")),
        }
    }

    if method == Method::POST && route == "chat" {
        check(
            !work.archived,
            StatusCode::CONFLICT,
            "Work 已归档，仅可查看。",
        )?;
        fields(&body_map, &["text", "mentions", "intent"])?;
        let text = content(&body_map, "text")?;
        check(
            !text.trim().is_empty(),
            StatusCode::BAD_REQUEST,
            "请填写聊天内容。",
        )?;
        check(
            text.len() <= 8 * 1024,
            StatusCode::PAYLOAD_TOO_LARGE,
            "单条聊天不能超过 8 KB。",
        )?;
        let intent = match body_map.get("intent") {
            None => "ask".to_string(),
            Some(Value::String(value))
                if ["ask", "execute", "approve"].contains(&value.as_str()) =>
            {
                value.clone()
            }
            Some(_) => return Err(AppError::bad_request("聊天意图无效。")),
        };
        if intent != "ask" {
            check(
                actor.role == "admin",
                StatusCode::FORBIDDEN,
                "只有人工管理员可以发送安排执行或确认执行指令。",
            )?;
        }
        let mentions = resolve_chat_mentions(&work, &text, body_map.get("mentions"))?;
        let now = now_iso();
        let human = actor.role == "admin";
        let author = Actor {
            id: actor.id.clone(),
            name: actor.name.clone(),
            role: if human {
                "human".into()
            } else {
                actor.role.clone()
            },
            seat_id: if human {
                "human".into()
            } else {
                actor.seat_id.clone()
            },
        };
        let _guard = state.lock_work(&work.id).await;
        let current_work = load_work_strict(&state, &work.id).await?;
        ensure_current_member(&current_work, &actor)?;
        check(
            !current_work.archived,
            StatusCode::CONFLICT,
            "Work 已归档，仅可查看。",
        )?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut tx = state.db.begin().await?;
        let seq: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM chat_messages WHERE work_id = ?",
        )
        .bind(&work.id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO chat_messages (id, work_id, seq, author, text, mentions, intent, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&id).bind(&work.id).bind(seq).bind(serde_json::to_string(&author)?).bind(&text)
            .bind(serde_json::to_string(&mentions)?).bind(&intent).bind(&now).execute(&mut *tx).await?;
        sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(&work.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        if intent != "ask" {
            insert_audit(
                &state,
                &format!("chat.{intent}"),
                Some(&work.id),
                Some(&author),
                json!({ "messageId": id, "mentions": mentions }),
            )
            .await;
        }
        state.notify_work(
            &work.id,
            json!({ "type": "chat", "messageId": id, "intent": intent, "updatedAt": now }),
        );
        let message = ChatMessage {
            id,
            work_id: work.id.clone(),
            seq,
            author,
            text,
            mentions,
            intent,
            created_at: now,
        };
        return Ok(created_json(json!({ "message": message })));
    }

    if route == "files" && method == Method::PUT {
        let upload_body = body_slot
            .take()
            .ok_or_else(|| AppError::bad_request("请求内容读取失败。"))?;
        return handle_upload_work_file(state.clone(), work, actor, &query, &headers, upload_body)
            .await;
    }

    if route == "files" && method == Method::DELETE {
        let _guard = state.lock_work(&work.id).await;
        let current_work = load_work_strict(&state, &work.id).await?;
        check(
            !current_work.archived,
            StatusCode::CONFLICT,
            "Work 已归档，仅可查看。",
        )?;
        let file_name = query_first(&query, "name")
            .and_then(safe_filename)
            .filter(|name| !name.starts_with(".upload-"))
            .ok_or_else(|| AppError::bad_request("文件名无效。"))?;
        let row = sqlx::query("SELECT sha256 FROM files WHERE work_id = ? AND name = ?")
            .bind(&work.id)
            .bind(&file_name)
            .fetch_optional(&state.db)
            .await?;
        let Some(row) = row else {
            return Err(AppError::not_found("没有找到这个 Work 文件。"));
        };
        let sha: String = row.get("sha256");
        let mut tx = state.db.begin().await?;
        sqlx::query("DELETE FROM files WHERE work_id = ? AND name = ?")
            .bind(&work.id)
            .bind(&file_name)
            .execute(&mut *tx)
            .await?;
        let refs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM files WHERE sha256 = ?")
            .bind(&sha)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        if refs == 0 {
            let _ = tokio::fs::remove_file(state.cfg.blobs_dir.join(&sha[..2]).join(&sha)).await;
        }
        insert_audit(
            &state,
            "file.delete",
            Some(&work.id),
            Some(&actor),
            json!({ "fileName": file_name }),
        )
        .await;
        state.notify_work(&work.id, json!({ "type": "files", "updatedAt": now_iso() }));
        return Ok(ok_json(json!({ "name": file_name })));
    }

    if method != Method::POST && method != Method::DELETE {
        return Err(AppError::not_found("接口不存在。"));
    }

    let _guard = state.lock_work(&work.id).await;
    let work = load_work_strict(&state, &work.id).await?;
    ensure_current_member(&work, &actor)?;
    if !matches!(route.as_str(), "works/update" | "revoke") {
        check(
            !work.archived,
            StatusCode::CONFLICT,
            "Work 已归档，仅可查看。",
        )?;
    }
    let now = now_iso();

    let result: AppResult<Response> = async {
        match (route.as_str(), method.clone()) {
            ("action", Method::POST) => {
                let payload=checklist::apply(&state,&work,&actor,&body_map,&now).await?;
                Ok(ok_json(payload))
            }
            ("works/update", Method::POST) => {
                let long_task_worker = work.is_long_task() && actor.role == "worker";
                check(
                    matches!(actor.role.as_str(), "admin" | "decision") || long_task_worker,
                    StatusCode::FORBIDDEN,
                    "仅管理员、决策席或长任务接力执行席可以修改 Work 约定。",
                )?;
                fields(&body_map, &["brief", "archived", "relay", "mode"])?;
                if long_task_worker {
                    check(
                        body_map.contains_key("brief")
                            && !body_map.contains_key("archived")
                            && !body_map.contains_key("relay")
                            && !body_map.contains_key("mode"),
                        StatusCode::FORBIDDEN,
                        "长任务接力执行席只能修改 Work 约定。",
                    )?;
                }
                if long_task_worker {
                    let task_id=work.long_task_id.as_deref().unwrap_or("");
                    let relay=relay::load_ctx(&state.db,task_id).await?;
                    let task=load_task(&state.db,&work.id,task_id).await?;
                    check(!checklist::has_plan(&state,task_id).await?
                        && task.is_some_and(|t|relay::is_active_status(&t.status))
                        && relay.as_ref().and_then(|r|r.open()).is_none_or(|leg|leg.seat_id==actor.seat_id),
                        StatusCode::FORBIDDEN,"清单建立后或其他成员执行时，任务要求由管理员维护。请通过讨论提出变更。")?;
                }
                if let Some(value) = body_map.get("mode") {
                    let mode = value
                        .as_str()
                        .ok_or_else(|| AppError::bad_request("Work 模式无效。"))?;
                    if mode != work.mode {
                        return Err(AppError::conflict(
                            "Work 模式创建后不可更改，请新建对应模式的 Work。",
                        ));
                    }
                }
                check(body_map.contains_key("brief") || body_map.contains_key("archived") || body_map.contains_key("relay"), StatusCode::BAD_REQUEST, "请填写需要修改的内容。")?;
                if body_map.contains_key("archived") {
                    check(actor.role == "admin", StatusCode::FORBIDDEN, "仅管理员可以归档或恢复 Work。")?;
                }
                if actor.role != "admin" { check(!work.archived, StatusCode::CONFLICT, "Work 已归档，仅可查看。")?; }
                let mut brief = work.brief.clone();
                let mut brief_updated_at = work.brief_updated_at.clone();
                let mut brief_updated_by = work.brief_updated_by.clone();
                let mut brief_changed = false;
                if body_map.contains_key("brief") {
                    let next_brief = content(&body_map, "brief")?;
                    if next_brief != work.brief {
                        brief_changed = true;
                        brief = next_brief;
                        brief_updated_at = Some(now.clone());
                        brief_updated_by = Some(serde_json::to_value(&actor).unwrap_or(Value::Null));
                    }
                }
                let mut archived = work.archived;
                if let Some(value) = body_map.get("archived") {
                    let flag = value.as_bool().ok_or_else(|| AppError::bad_request("归档状态无效。"))?;
                    archived = flag;
                }
                let mut relay_settings = work.relay.clone();
                if body_map.contains_key("relay") {
                    if !work.is_long_task() {
                        return Err(AppError::bad_request(
                            "普通 Work 不支持接力设置，请使用长任务。",
                        ));
                    }
                    relay_settings = relay::work_relay_settings(body_map.get("relay"), &work.relay)?;
                    relay_settings.default_on = true;
                }
                let mut tx = state.db.begin().await?;
                sqlx::query("UPDATE works SET brief = ?, archived = ?, brief_updated_at = ?, brief_updated_by = ?, relay_default = ?, relay_window_minutes = ?, relay_checkpoint_interval_min = ?, relay_lease_minutes = ?, updated_at = ? WHERE id = ?")
                    .bind(&brief).bind(if archived { 1 } else { 0 }).bind(&brief_updated_at)
                    .bind(brief_updated_by.as_ref().map(|v| v.to_string()))
                    .bind(if relay_settings.default_on { 1 } else { 0 })
                    .bind(relay_settings.window_minutes)
                    .bind(relay_settings.checkpoint_interval_min)
                    .bind(relay_settings.lease_minutes)
                    .bind(&now).bind(&work.id)
                    .execute(&mut *tx).await?;
                if brief_changed && work.is_long_task() {
                    if let Some(id)=&work.long_task_id {
                        let entry=relay::relay_event(&actor,1,"brief","任务要求已更新，请按最新要求核对清单。".into(),
                            Some(json!({"previous":work.brief,"brief":brief})),&now);
                        relay::insert_event(&mut tx,&work.id,id,&entry).await?;
                    }
                }
                if archived { sqlx::query("DELETE FROM invitations WHERE work_id = ?").bind(&work.id).execute(&mut *tx).await?; }
                tx.commit().await?;
                let mut updated = work.clone();
                updated.brief = brief; updated.archived = archived; updated.brief_updated_at = brief_updated_at;
                updated.brief_updated_by = brief_updated_by; updated.relay = relay_settings; updated.updated_at = now.clone();
                insert_audit(&state, "work.update", Some(&work.id), Some(&actor), json!({ "archived": archived, "briefChanged": brief_changed, "relayChanged": body_map.contains_key("relay") })).await;
                state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
                let public = public_work_loaded(&state, &updated, Some(&actor.role)).await?;
                Ok(ok_json(json!({ "work": public })))
            }
            ("revoke", Method::POST) => {
                fields(&body_map, &["seatId", "memberId"])?;
                let seat_id = body_map.get("seatId").and_then(Value::as_str).unwrap_or("");
                let member_id = body_map.get("memberId").and_then(Value::as_str).unwrap_or("");
                let seat = work.seats.iter().find(|seat| seat.id == seat_id).cloned()
                    .ok_or_else(|| AppError::conflict("成员已变化，请刷新后重试。"))?;
                let member = seat.member.clone().filter(|member| member.id == member_id)
                    .ok_or_else(|| AppError::conflict("成员已变化，请刷新后重试。"))?;
                insert_audit(&state, "member.revoke", Some(&work.id), Some(&actor), json!({ "seatId": seat.id, "memberId": member.id, "name": member.name })).await;
                state.remove_presence(&work.id, &member.id);
                let mut tx = state.db.begin().await?;
                checklist::release_revoked(&mut tx,&work,&seat.id,&now).await?;
                sqlx::query("UPDATE seats SET member = NULL WHERE work_id = ? AND id = ?").bind(&work.id).bind(&seat.id).execute(&mut *tx).await?;
                sqlx::query("DELETE FROM invitations WHERE work_id = ? AND (seat_id IS NULL OR seat_id = ?)").bind(&work.id).bind(&seat.id).execute(&mut *tx).await?;
                sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?").bind(&now).bind(&work.id).execute(&mut *tx).await?;
                tx.commit().await?;
                let mut updated = work.clone();
                if let Some(target) = updated.seats.iter_mut().find(|s| s.id == seat.id) { target.member = None; }
                updated.updated_at = now.clone();
                state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
                let public = public_work_loaded(&state, &updated, Some(&actor.role)).await?;
                Ok(ok_json(json!({ "work": public })))
            }
            ("seats", Method::POST) => {
                fields(&body_map, &["role", "count"])?;
                let role = body_map.get("role").and_then(Value::as_str).unwrap_or("");
                check(["reviewer", "worker", "source"].contains(&role), StatusCode::BAD_REQUEST, "决策席固定 1 个，只能增加评审、执行或资料员席位。")?;
                if work.is_long_task() {
                    check(role == "worker", StatusCode::BAD_REQUEST, "长任务只能增加接力执行席位。")?;
                }
                let count = body_map.get("count").and_then(Value::as_i64).filter(|count| *count >= 1)
                    .ok_or_else(|| AppError::bad_request("增加席位数量应为 1 至 50。"))?;
                let used = work.seats.iter().filter(|seat| seat.role == role).count() as i64;
                check(used + count <= 50, StatusCode::BAD_REQUEST, &format!("{}席位最多 50 个。", role_label(role)))?;
                let mut max_index = 0i64;
                for seat in &work.seats {
                    if seat.role != role { continue; }
                    if let Some((_, suffix)) = seat.id.rsplit_once('-') {
                        if let Ok(index) = suffix.parse::<i64>() { max_index = max_index.max(index); }
                    }
                }
                let mut added = Vec::new();
                let mut tx = state.db.begin().await?;
                for index in 1..=count {
                    let seat = Seat {
                        id: format!("{role}-{}", max_index + index), role: role.into(),
                        label: format!("{} {}", role_label(role), max_index + index), member: None,
                    };
                    sqlx::query("INSERT INTO seats (work_id, id, role, label, member) VALUES (?, ?, ?, ?, NULL)")
                        .bind(&work.id).bind(&seat.id).bind(&seat.role).bind(&seat.label).execute(&mut *tx).await?;
                    added.push(seat);
                }
                sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?").bind(&now).bind(&work.id).execute(&mut *tx).await?;
                tx.commit().await?;
                insert_audit(&state, "seats.add", Some(&work.id), Some(&actor), json!({ "role": role, "count": count, "seatIds": added.iter().map(|s| s.id.clone()).collect::<Vec<_>>() })).await;
                let mut updated = work.clone();
                updated.seats.extend(added.iter().cloned());
                updated.updated_at = now.clone();
                state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
                let public = public_work_loaded(&state, &updated, Some(&actor.role)).await?;
                Ok(created_json(json!({ "work": public, "seats": added.iter().map(seat_public).collect::<Vec<_>>() })))
            }
            ("invitations", Method::POST) => {
                let issued = issue_invite(&state, &work, &body_map, &now).await?;
                let seat_id = issued.get("seatId").cloned().unwrap_or(Value::Null);
                let expires_at = issued.get("expiresAt").cloned().unwrap_or(Value::Null);
                insert_audit(&state, "invite.create", Some(&work.id), Some(&actor), json!({ "seatId": seat_id, "expiresAt": expires_at })).await;
                sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?").bind(&now).bind(&work.id).execute(&state.db).await?;
                state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
                Ok(created_json(issued))
            }
            ("tasks", Method::POST) => {
                if work.is_long_task() {
                    return Err(AppError::conflict(
                        "长任务不支持单独新建任务，请新建一个长任务。",
                    ));
                }
                if body_map.contains_key("relay") {
                    return Err(AppError::bad_request(
                        "普通 Work 不支持接力，请使用长任务。",
                    ));
                }
                let existing_tasks = load_tasks(&state.db, &work.id).await?;
                let existing_deps = crate::db::load_dependencies(&state.db, &work.id).await?;
                let dep_specs = if let Some(raw) = body_map.get("dependsOn") {
                    Some(workflow::validate_dependencies(
                        &work,
                        None,
                        raw,
                        &existing_tasks,
                        &existing_deps,
                    )?)
                } else {
                    None
                };
                let tasks_count = existing_tasks.len();
                let checklist_store = if let Some(raw) = body_map.get("checklist") {
                    Some(collab_checklist::parse_create(raw, &now)?)
                } else {
                    None
                };
                let (task, _) = workflow::create_task(&work, &actor, &body_map, &now, tasks_count)?;
                let mut tx = state.db.begin().await?;
                sqlx::query("INSERT INTO tasks (id, work_id, title, detail, priority, owner, reviewers, requester, requester_id, status, round, paused_from, created_at, updated_at, event_count) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, 0)")
                    .bind(&task.id).bind(&task.work_id).bind(&task.title).bind(&task.detail).bind(&task.priority)
                    .bind(&task.owner).bind(serde_json::to_string(&task.reviewers)?).bind(&task.requester).bind(&task.requester_id)
                    .bind(&task.status).bind(task.round).bind(&task.created_at).bind(&task.updated_at)
                    .execute(&mut *tx).await?;
                if let Some(specs) = &dep_specs {
                    for (position, spec) in specs.iter().enumerate() {
                        sqlx::query("INSERT INTO task_dependencies (work_id, task_id, depends_on_task_id, require_round, condition, position, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
                            .bind(&work.id)
                            .bind(&task.id)
                            .bind(&spec.upstream_id)
                            .bind(spec.require_round)
                            .bind(&spec.condition)
                            .bind(position as i64)
                            .bind(&now)
                            .execute(&mut *tx)
                            .await?;
                    }
                }
                if let Some(store) = &checklist_store {
                    let data = collab_checklist::encode(store)?;
                    sqlx::query("INSERT INTO collab_task_checklists (task_id, work_id, data, updated_at) VALUES (?, ?, ?, ?)")
                        .bind(&task.id).bind(&work.id).bind(&data).bind(&now)
                        .execute(&mut *tx).await?;
                }
                sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?").bind(&now).bind(&work.id).execute(&mut *tx).await?;
                tx.commit().await?;
                state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
                let ctx = workflow::load_collab_context(&state, &work).await?;
                let mut view = workflow::task_view_ctx(&task, &[], &actor, false, false, false, Some(&ctx));
                collab_checklist::attach(&state, &work, &task, &[], &mut view).await?;
                Ok(created_json(json!({ "task": view })))
            }
            ("tasks/relay", Method::POST) => {
                if work.is_long_task() && !is_admin && !checklist::accepts_legacy_write(&state,work.long_task_id.as_deref().unwrap_or("")).await? {
                    return Err(AppError::conflict("已进入清单流程，请读取 GET /api/agent/next 并用 POST /api/agent/action 接手或更新，不能用旧操作覆盖。"));
                }
                // A human transfer dialog may have been open while the worker saved progress.
                if is_admin && body_map.get("action").and_then(Value::as_str) == Some("force") {
                    if let Some(version)=body_map.remove("version") {
                        let latest=checklist::next(&state,&work,&actor).await?;
                        check(version==latest["version"],StatusCode::CONFLICT,"进度已更新，请关闭对话框，刷新后核对再换人。")?;
                    }
                }
                let payload = relay::action(&state, &work, &actor, &body_map, &now).await?;
                insert_audit(&state, "task.relay", Some(&work.id), Some(&actor), json!({
                    "taskId": body_map.get("id"),
                    "action": body_map.get("action"),
                })).await;
                Ok(ok_json(payload))
            }
            ("tasks/update", Method::POST) => {
                let task_id = body_map.get("id").and_then(Value::as_str).ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
                if work.is_long_task() && (body_map.contains_key("status") || body_map.contains_key("owner")
                    || body_map.contains_key("checklist")
                    || matches!(body_map.get("append").and_then(|a|a.get("type")).and_then(Value::as_str),Some("progress"|"report"))) {
                    return Err(AppError::conflict("接力任务按清单执行，请读取 GET /api/agent/next，使用 POST /api/agent/action 保存进展或提交交付。"));
                }
                let task = load_task(&state.db, &work.id, task_id).await?.ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
                let prior_events = load_events(&state.db, &task.id).await?;
                let prior_len = prior_events.len();
                let checklist_files = if work.is_long_task() {
                    Vec::new()
                } else {
                    load_files(&state.db, &work.id).await?
                };
                let prior_checklist = if work.is_long_task() {
                    None
                } else {
                    collab_checklist::load(&state.db, &task.id).await?
                };
                let collab_ctx = if work.is_long_task() {
                    None
                } else {
                    Some(workflow::load_collab_context(&state, &work).await?)
                };
                let dep_specs = if let Some(raw) = body_map.get("dependsOn") {
                    if work.is_long_task() {
                        return Err(AppError::bad_request(
                            "接力任务按清单执行，不支持 dependsOn 前置条件。",
                        ));
                    }
                    let ctx = collab_ctx.as_ref().expect("collab context");
                    Some(workflow::validate_dependencies(
                        &work,
                        Some(&task.id),
                        raw,
                        &ctx.tasks,
                        &ctx.deps,
                    )?)
                } else {
                    None
                };
                let definition = if body_map.contains_key("checklist") && !work.is_long_task() {
                    Some(collab_checklist::apply_definition(
                        &work,
                        &task,
                        prior_checklist.as_ref(),
                        body_map.get("checklist").unwrap(),
                        &actor,
                        &now,
                    )?)
                } else {
                    None
                };
                let (definition_update, checklist_change) = match definition {
                    Some((store, summary)) => {
                        if summary.is_empty() && prior_checklist.is_some() {
                            (None, None)
                        } else {
                            let change = (!summary.is_empty()).then_some(summary);
                            (Some(store), change)
                        }
                    }
                    None => (None, None),
                };
                let (updated, mut events) = workflow::update_task(
                    &work,
                    &task,
                    &prior_events,
                    &actor,
                    &body_map,
                    &now,
                    workflow::UpdateExtras {
                        ctx: collab_ctx.as_ref(),
                        dependency_specs: dep_specs.as_deref(),
                        checklist_change: checklist_change.as_deref(),
                    },
                )?;
                let flow_checklist = if work.is_long_task() {
                    None
                } else {
                    collab_checklist::apply_flow(
                        &work,
                        &task,
                        &updated,
                        &prior_events,
                        &mut events,
                        prior_len,
                        prior_checklist.as_ref(),
                        &actor,
                        &body_map,
                        &checklist_files,
                        &now,
                    )?
                };
                let checklist_to_save = definition_update.or(flow_checklist);
                let new_events = &events[prior_len..];
                let mut tx = state.db.begin().await?;
                for (offset, event) in new_events.iter().enumerate() {
                    let seq = (prior_len + offset + 1) as i64;
                    sqlx::query("INSERT INTO task_events (id, work_id, task_id, seq, type, member_id, author, role, seat_id, round, text, verdict, from_status, to_status, target, reply_to, meta, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                        .bind(&event.id).bind(&work.id).bind(&task.id).bind(seq).bind(&event.kind).bind(&event.member_id)
                        .bind(&event.author).bind(&event.role).bind(&event.seat_id).bind(event.round).bind(&event.text)
                        .bind(&event.verdict).bind(&event.from).bind(&event.to).bind(&event.target).bind(&event.reply_to)
                        .bind(event.meta.as_ref().map(|value| value.to_string()))
                        .bind(&event.created_at).execute(&mut *tx).await?;
                }
                sqlx::query("UPDATE tasks SET title = ?, detail = ?, priority = ?, owner = ?, reviewers = ?, status = ?, round = ?, paused_from = ?, updated_at = ?, event_count = ? WHERE id = ?")
                    .bind(&updated.title).bind(&updated.detail).bind(&updated.priority).bind(&updated.owner)
                    .bind(serde_json::to_string(&updated.reviewers)?).bind(&updated.status).bind(updated.round)
                    .bind(&updated.paused_from).bind(&updated.updated_at).bind(updated.event_count).bind(&task.id)
                    .execute(&mut *tx).await?;
                if let Some(specs) = &dep_specs {
                    sqlx::query("DELETE FROM task_dependencies WHERE work_id = ? AND task_id = ?")
                        .bind(&work.id)
                        .bind(&task.id)
                        .execute(&mut *tx)
                        .await?;
                    for (position, spec) in specs.iter().enumerate() {
                        sqlx::query("INSERT INTO task_dependencies (work_id, task_id, depends_on_task_id, require_round, condition, position, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
                            .bind(&work.id)
                            .bind(&task.id)
                            .bind(&spec.upstream_id)
                            .bind(spec.require_round)
                            .bind(&spec.condition)
                            .bind(position as i64)
                            .bind(&now)
                            .execute(&mut *tx)
                            .await?;
                    }
                }
                if let Some(store) = &checklist_to_save {
                    let data = collab_checklist::encode(store)?;
                    sqlx::query("INSERT INTO collab_task_checklists (task_id, work_id, data, updated_at) VALUES (?, ?, ?, ?) ON CONFLICT(task_id) DO UPDATE SET data = excluded.data, updated_at = excluded.updated_at")
                        .bind(&task.id).bind(&work.id).bind(&data).bind(&now)
                        .execute(&mut *tx).await?;
                }
                sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?").bind(&now).bind(&work.id).execute(&mut *tx).await?;
                tx.commit().await?;
                if work.is_long_task() {
                    relay::sync_leg_with_status(&state, &task.id, &updated.status, &now).await?;
                }
                state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
                let mut view = if work.is_long_task() {
                    task_view(&updated, &events, &actor, false, false, true)
                } else {
                    let ctx = workflow::load_collab_context(&state, &work).await?;
                    workflow::task_view_ctx(
                        &updated,
                        &events,
                        &actor,
                        false,
                        false,
                        false,
                        Some(&ctx),
                    )
                };
                if work.is_long_task() {
                    if let Some(relay_ctx) = relay::load_ctx(&state.db, &task.id).await? {
                        checklist::attach(&state,&work,&updated,&events,&relay_ctx,&actor,&mut view).await?;
                    }
                } else {
                    collab_checklist::attach(&state, &work, &updated, &events, &mut view).await?;
                }
                Ok(ok_json(json!({ "task": view })))
            }
            ("tasks/control", Method::POST) => {
                let task_id = body_map.get("id").and_then(Value::as_str).ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
                let task = load_task(&state.db, &work.id, task_id).await?.ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
                if is_admin && work.is_long_task() && body_map.get("action").and_then(Value::as_str)==Some("complete") {
                    check(body_map.get("note").and_then(Value::as_str).is_some_and(|s|!s.trim().is_empty()), StatusCode::CONFLICT,
                        "人工结案请用 note 说明原因，不会将未验收的清单项标记为通过。")?;
                }
                let prior_events = load_events(&state.db, &task.id).await?;
                let prior_len = prior_events.len();
                let (updated, events) = workflow::control_task(&work, &task, &prior_events, &actor, &body_map, &now)?;
                let new_events = &events[prior_len..];
                let mut tx = state.db.begin().await?;
                for (offset, event) in new_events.iter().enumerate() {
                    let seq = (prior_len + offset + 1) as i64;
                    sqlx::query("INSERT INTO task_events (id, work_id, task_id, seq, type, member_id, author, role, seat_id, round, text, verdict, from_status, to_status, target, reply_to, meta, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                        .bind(&event.id).bind(&work.id).bind(&task.id).bind(seq).bind(&event.kind).bind(&event.member_id)
                        .bind(&event.author).bind(&event.role).bind(&event.seat_id).bind(event.round).bind(&event.text)
                        .bind(&event.verdict).bind(&event.from).bind(&event.to).bind(&event.target).bind(&event.reply_to)
                        .bind(event.meta.as_ref().map(|value| value.to_string()))
                        .bind(&event.created_at).execute(&mut *tx).await?;
                }
                sqlx::query("UPDATE tasks SET status = ?, round = ?, paused_from = ?, updated_at = ?, event_count = ? WHERE id = ?")
                    .bind(&updated.status).bind(updated.round).bind(&updated.paused_from).bind(&updated.updated_at)
                    .bind(updated.event_count).bind(&task.id).execute(&mut *tx).await?;
                sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?").bind(&now).bind(&work.id).execute(&mut *tx).await?;
                tx.commit().await?;
                if work.is_long_task() {
                    relay::sync_leg_with_status(&state, &task.id, &updated.status, &now).await?;
                }
                insert_audit(&state, "task.control", Some(&work.id), Some(&actor), json!({ "taskId": task.id, "action": body_map.get("action") })).await;
                state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
                let mut view = if work.is_long_task() {
                    task_view(&updated, &events, &actor, false, false, true)
                } else {
                    let ctx = workflow::load_collab_context(&state, &work).await?;
                    workflow::task_view_ctx(
                        &updated,
                        &events,
                        &actor,
                        false,
                        false,
                        false,
                        Some(&ctx),
                    )
                };
                if work.is_long_task() {
                    if let Some(relay_ctx) = relay::load_ctx(&state.db, &task.id).await? {
                        checklist::attach(&state,&work,&updated,&events,&relay_ctx,&actor,&mut view).await?;
                    }
                } else {
                    collab_checklist::attach(&state, &work, &updated, &events, &mut view).await?;
                }
                Ok(ok_json(json!({ "task": view })))
            }
            ("tasks", Method::DELETE) => {
                if work.is_long_task() {
                    return Err(AppError::conflict(
                        "长任务不能单独删除执行记录；请完成或关闭长任务。",
                    ));
                }
                let task_id = query_first(&query, "id").unwrap_or("");
                let task = load_task(&state.db, &work.id, task_id).await?.ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
                let mut tx = state.db.begin().await?;
                sqlx::query("DELETE FROM tasks WHERE work_id = ? AND id = ?").bind(&work.id).bind(&task.id).execute(&mut *tx).await?;
                sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?").bind(&now).bind(&work.id).execute(&mut *tx).await?;
                tx.commit().await?;
                insert_audit(&state, "task.delete", Some(&work.id), Some(&actor), json!({ "taskId": task.id })).await;
                state.notify_work(&work.id, json!({ "type": "work", "updatedAt": now }));
                Ok(ok_json(json!({ "id": task.id })))
            }
            _ => Err(AppError::not_found("接口不存在。")),
        }
    }.await;
    result
}

pub fn agent_fallback() -> Response {
    json_response(StatusCode::NOT_FOUND, &json!({ "error": "接口不存在。" }))
}
