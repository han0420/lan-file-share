use crate::error::AppResult;
use crate::model::{public_member, Actor, ChatMessage, Event, Member, Seat, Task, Work, WorkFile};
use crate::state::{digest_hex, now_ms, percent_encode_component, AppState};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

type HmacSha256 = Hmac<Sha256>;

pub async fn load_work(pool: &SqlitePool, id: &str) -> AppResult<Option<Work>> {
    let row = sqlx::query(
        "SELECT id, name, brief, archived, brief_updated_at, brief_updated_by, relay_default, relay_window_minutes, relay_checkpoint_interval_min, relay_lease_minutes, mode, long_task_id, created_at, updated_at FROM works WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let mut work = Work {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        brief: row.try_get("brief")?,
        archived: row.try_get::<i64, _>("archived")? != 0,
        brief_updated_at: row.try_get("brief_updated_at")?,
        brief_updated_by: row
            .try_get::<Option<String>, _>("brief_updated_by")?
            .and_then(|raw| serde_json::from_str(&raw).ok()),
        relay: crate::model::WorkRelaySettings {
            default_on: row.try_get::<i64, _>("relay_default")? != 0,
            window_minutes: row.try_get("relay_window_minutes")?,
            checkpoint_interval_min: row.try_get("relay_checkpoint_interval_min")?,
            lease_minutes: row.try_get("relay_lease_minutes")?,
        },
        mode: row.try_get("mode")?,
        long_task_id: row.try_get("long_task_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        seats: Vec::new(),
    };
    let seat_rows = sqlx::query(
        "SELECT id, role, label, member FROM seats WHERE work_id = ? ORDER BY rowid ASC",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    for row in seat_rows {
        let member_raw: Option<String> = row.try_get("member")?;
        let member: Option<Member> = member_raw.and_then(|raw| serde_json::from_str(&raw).ok());
        work.seats.push(Seat {
            id: row.try_get("id")?,
            role: row.try_get("role")?,
            label: row.try_get("label")?,
            member,
        });
    }
    Ok(Some(work))
}

pub async fn load_work_strict(state: &AppState, id: &str) -> AppResult<Work> {
    load_work(&state.db, id)
        .await?
        .ok_or_else(|| crate::error::AppError::not_found("没有找到这个 Work。"))
}

fn task_from_row(row: &SqliteRow) -> AppResult<Task> {
    let reviewers_raw: String = row.try_get("reviewers")?;
    Ok(Task {
        id: row.try_get("id")?,
        work_id: row.try_get("work_id")?,
        title: row.try_get("title")?,
        detail: row.try_get("detail")?,
        priority: row.try_get("priority")?,
        owner: row.try_get("owner")?,
        reviewers: serde_json::from_str(&reviewers_raw).unwrap_or_default(),
        requester: row.try_get("requester")?,
        requester_id: row.try_get("requester_id")?,
        status: row.try_get("status")?,
        round: row.try_get("round")?,
        paused_from: row.try_get("paused_from")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        event_count: row.try_get("event_count")?,
    })
}

const TASK_COLS: &str = "id, work_id, title, detail, priority, owner, reviewers, requester, requester_id, status, round, paused_from, created_at, updated_at, event_count";

pub async fn load_tasks(pool: &SqlitePool, work_id: &str) -> AppResult<Vec<Task>> {
    // Creation order is the stable base order; callers apply dependency/priority sorting.
    // Never order by updated_at: title edits and notes must not reorder pending work.
    let rows = sqlx::query(&format!(
        "SELECT {TASK_COLS} FROM tasks WHERE work_id = ? ORDER BY created_at ASC, rowid ASC"
    ))
    .bind(work_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(task_from_row).collect()
}

pub async fn load_dependencies(
    pool: &SqlitePool,
    work_id: &str,
) -> AppResult<std::collections::HashMap<String, Vec<crate::model::TaskDependency>>> {
    let rows = sqlx::query(
        "SELECT work_id, task_id, depends_on_task_id, require_round, condition, position, created_at \
         FROM task_dependencies WHERE work_id = ? ORDER BY task_id ASC, position ASC, depends_on_task_id ASC",
    )
    .bind(work_id)
    .fetch_all(pool)
    .await?;
    let mut map: std::collections::HashMap<String, Vec<crate::model::TaskDependency>> =
        std::collections::HashMap::new();
    for row in rows {
        let dependency = crate::model::TaskDependency {
            work_id: row.try_get("work_id")?,
            task_id: row.try_get("task_id")?,
            depends_on_task_id: row.try_get("depends_on_task_id")?,
            require_round: row.try_get("require_round")?,
            condition: row.try_get("condition")?,
            position: row.try_get("position")?,
            created_at: row.try_get("created_at")?,
        };
        map.entry(dependency.task_id.clone())
            .or_default()
            .push(dependency);
    }
    Ok(map)
}

pub async fn load_task(pool: &SqlitePool, work_id: &str, id: &str) -> AppResult<Option<Task>> {
    let row = sqlx::query(&format!(
        "SELECT {TASK_COLS} FROM tasks WHERE work_id = ? AND id = ?"
    ))
    .bind(work_id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(task_from_row).transpose()
}

pub async fn load_events(pool: &SqlitePool, task_id: &str) -> AppResult<Vec<Event>> {
    let rows = sqlx::query(
        "SELECT id, member_id, author, role, seat_id, round, type, text, verdict, from_status, to_status, target, reply_to, meta, created_at \
         FROM task_events WHERE task_id = ? ORDER BY seq ASC",
    )
    .bind(task_id)
    .fetch_all(pool)
    .await?;
    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        events.push(Event {
            id: row.try_get("id")?,
            member_id: row.try_get("member_id")?,
            author: row.try_get("author")?,
            role: row.try_get("role")?,
            seat_id: row.try_get("seat_id")?,
            round: row.try_get("round")?,
            kind: row.try_get("type")?,
            text: row.try_get("text")?,
            verdict: row.try_get("verdict")?,
            from: row.try_get("from_status")?,
            to: row.try_get("to_status")?,
            target: row.try_get("target")?,
            reply_to: row.try_get("reply_to")?,
            meta: row
                .try_get::<Option<String>, _>("meta")?
                .and_then(|raw| serde_json::from_str(&raw).ok()),
            created_at: row.try_get("created_at")?,
        });
    }
    Ok(events)
}

pub fn public_work<'a>(
    state: &'a AppState,
    work: &'a Work,
    task_count: i64,
    active_count: i64,
    viewer_role: Option<&str>,
) -> Value {
    let mut seats: Vec<Value> = Vec::new();
    let mut online_seats = 0usize;
    for seat in &work.seats {
        let member_value = match &seat.member {
            Some(member) => {
                let (online, last_seen, last_poll) = state.presence_state(&work.id, &member.id);
                if online {
                    online_seats += 1;
                }
                let mut value = public_member(member);
                if let Some(obj) = value.as_object_mut() {
                    obj.insert(
                        "presence".into(),
                        json!({ "online": online, "lastSeenAt": last_seen, "lastPollAt": last_poll }),
                    );
                }
                value
            }
            None => Value::Null,
        };
        seats.push(json!({ "id": seat.id, "role": seat.role, "label": seat.label, "member": member_value }));
    }
    if viewer_role == Some("admin") {
        online_seats += 1;
        seats.insert(
            0,
            json!({
                "id": "human", "role": "human", "label": "人工",
                "member": {
                    "id": "admin", "name": "管理员", "role": "human", "seatId": "human",
                    "presence": { "online": true, "lastSeenAt": crate::state::now_iso(), "lastPollAt": null },
                },
            }),
        );
    }
    json!({
        "id": work.id,
        "name": work.name,
        "brief": work.brief,
        "archived": work.archived,
        "briefUpdatedAt": work.brief_updated_at,
        "briefUpdatedBy": work.brief_updated_by,
        "relay": {
            "defaultOn": work.relay.default_on,
            "windowMinutes": work.relay.window_minutes,
            "checkpointIntervalMin": work.relay.checkpoint_interval_min,
            "leaseMinutes": work.relay.lease_minutes,
        },
        "mode": work.mode,
        "longTaskId": work.long_task_id,
        "createdAt": work.created_at,
        "updatedAt": work.updated_at,
        "taskCount": task_count,
        "activeCount": active_count,
        "onlineSeats": online_seats,
        "seats": seats,
    })
}

pub async fn work_counts(pool: &SqlitePool, work_id: &str) -> AppResult<(i64, i64)> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS total, COALESCE(SUM(CASE WHEN status NOT IN ('done','failed','closed') THEN 1 ELSE 0 END), 0) AS active FROM tasks WHERE work_id = ?",
    )
    .bind(work_id)
    .fetch_one(pool)
    .await?;
    Ok((row.try_get("total")?, row.try_get("active")?))
}

pub async fn public_work_loaded(
    state: &AppState,
    work: &Work,
    viewer_role: Option<&str>,
) -> AppResult<Value> {
    let (total, active) = work_counts(&state.db, &work.id).await?;
    Ok(public_work(state, work, total, active, viewer_role))
}

pub fn sign_file_url(state: &AppState, work_id: &str, file_name: &str) -> (String, String) {
    let expires_ms = now_ms() + state.cfg.file_download_lifetime_ms;
    let mut mac = HmacSha256::new_from_slice(state.download_key.as_bytes()).expect("hmac key");
    mac.update(format!("{work_id}\n{file_name}\n{expires_ms}").as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    let url = format!(
        "/api/agent/files/download?workId={}&name={}&exp={}&sig={}",
        percent_encode_component(work_id),
        percent_encode_component(file_name),
        expires_ms,
        sig
    );
    let expires_at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(expires_ms)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(crate::state::now_iso);
    (url, expires_at)
}

pub fn file_json(state: &AppState, file: &WorkFile, uploaded_by: Option<Value>) -> Value {
    let (url, expires_at) = sign_file_url(state, &file.work_id, &file.name);
    let server_renamed = file
        .source_name
        .as_deref()
        .is_some_and(|source| source != file.name);
    let name_basis = if file.source_name.is_some() {
        "source_name"
    } else {
        "server_name"
    };
    json!({
        "name": file.name,
        "sourceName": file.source_name,
        "nameBasis": name_basis,
        "serverRenamed": server_renamed,
        "bytes": file.bytes,
        "updatedAt": file.uploaded_at,
        "uploadedAt": file.uploaded_at,
        "uploadedBy": uploaded_by.or_else(|| file.uploaded_by.clone()),
        "taskId": file.task_id,
        "sha256": file.sha256,
        "downloadUrl": url,
        "expiresAt": expires_at,
        "url": url,
    })
}

pub async fn load_files(pool: &SqlitePool, work_id: &str) -> AppResult<Vec<WorkFile>> {
    let rows = sqlx::query(
        "SELECT work_id, name, sha256, bytes, task_id, uploaded_at, uploaded_by, source_name FROM files WHERE work_id = ? ORDER BY name ASC",
    )
    .bind(work_id)
    .fetch_all(pool)
    .await?;
    let mut files = Vec::new();
    for row in rows {
        let uploaded_by_raw: Option<String> = row.try_get("uploaded_by")?;
        files.push(WorkFile {
            work_id: row.try_get("work_id")?,
            name: row.try_get("name")?,
            sha256: row.try_get("sha256")?,
            bytes: row.try_get("bytes")?,
            task_id: row.try_get("task_id")?,
            uploaded_at: row.try_get("uploaded_at")?,
            uploaded_by: uploaded_by_raw.and_then(|raw| serde_json::from_str(&raw).ok()),
            source_name: row.try_get("source_name")?,
        });
    }
    Ok(files)
}

pub async fn load_chat(
    pool: &SqlitePool,
    work_id: &str,
    limit: i64,
) -> AppResult<(Vec<ChatMessage>, i64)> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chat_messages WHERE work_id = ?")
        .bind(work_id)
        .fetch_one(pool)
        .await?;
    let capped = limit.clamp(1, 200);
    let rows = sqlx::query(
        "SELECT id, work_id, seq, author, text, mentions, intent, created_at FROM chat_messages WHERE work_id = ? ORDER BY seq DESC LIMIT ?",
    )
    .bind(work_id)
    .bind(capped)
    .fetch_all(pool)
    .await?;
    let mut messages = Vec::with_capacity(rows.len());
    for row in rows {
        let author_raw: String = row.try_get("author")?;
        let mentions_raw: String = row.try_get("mentions")?;
        messages.push(ChatMessage {
            id: row.try_get("id")?,
            work_id: row.try_get("work_id")?,
            seq: row.try_get("seq")?,
            author: serde_json::from_str(&author_raw).unwrap_or(Actor::admin()),
            text: row.try_get("text")?,
            mentions: serde_json::from_str(&mentions_raw).unwrap_or_default(),
            intent: row.try_get("intent")?,
            created_at: row.try_get("created_at")?,
        });
    }
    messages.reverse();
    Ok((messages, total))
}

pub fn member_token_hash(token: &str) -> String {
    digest_hex(token)
}
