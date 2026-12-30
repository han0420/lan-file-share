use crate::db::{load_events, load_task};
use crate::error::{AppError, AppResult};
use crate::model::{Actor, Event, Task, Work, WorkRelaySettings};
use crate::state::{now_iso, now_ms, AppState};
use serde_json::{json, Map, Value};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;
use uuid::Uuid;

const RELAY_COLS: &str = "task_id, work_id, enabled, window_minutes, checkpoint_interval_min, lease_minutes, leg, leg_started_at, lease_until, last_checkpoint_at, last_checkpoint_seq, checkpoint_count, budget_low, next_seat, version";
const LEG_COLS: &str = "task_id, leg, seat_id, member_name, started_at, ended_at, end_reason, verified, checkpoint_seq";
const BODY_FIELDS: &[&str] = &[
    "id",
    "action",
    "append",
    "windowMinutes",
    "checkpointIntervalMin",
    "leaseMinutes",
    "verify",
    "note",
    "reason",
    "nextSeat",
    "toSeat",
];
const CHECKPOINT_FIELDS: &[&str] = &[
    "text",
    "plan",
    "next",
    "verify",
    "anchors",
    "risks",
    "questions",
    "budget",
];

#[derive(Clone, Debug)]
pub struct RelayRow {
    pub task_id: String,
    pub work_id: String,
    pub enabled: bool,
    pub window_minutes: i64,
    pub checkpoint_interval_min: i64,
    pub lease_minutes: i64,
    pub leg: i64,
    pub leg_started_at: Option<String>,
    pub lease_until: Option<String>,
    pub last_checkpoint_at: Option<String>,
    pub last_checkpoint_seq: i64,
    pub checkpoint_count: i64,
    pub budget_low: bool,
    pub next_seat: Option<String>,
    pub version: i64,
}

#[derive(Clone, Debug)]
pub struct RelayLeg {
    pub task_id: String,
    pub leg: i64,
    pub seat_id: String,
    pub member_name: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub end_reason: Option<String>,
    pub verified: Option<String>,
    pub checkpoint_seq: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct RelayCtx {
    pub row: RelayRow,
    pub legs: Vec<RelayLeg>,
}

impl RelayCtx {
    pub fn open(&self) -> Option<&RelayLeg> {
        self.legs.iter().find(|leg| leg.ended_at.is_none())
    }
}

fn relay_from_row(row: &SqliteRow) -> AppResult<RelayRow> {
    Ok(RelayRow {
        task_id: row.try_get("task_id")?,
        work_id: row.try_get("work_id")?,
        enabled: row.try_get::<i64, _>("enabled")? != 0,
        window_minutes: row.try_get("window_minutes")?,
        checkpoint_interval_min: row.try_get("checkpoint_interval_min")?,
        lease_minutes: row.try_get("lease_minutes")?,
        leg: row.try_get("leg")?,
        leg_started_at: row.try_get("leg_started_at")?,
        lease_until: row.try_get("lease_until")?,
        last_checkpoint_at: row.try_get("last_checkpoint_at")?,
        last_checkpoint_seq: row.try_get("last_checkpoint_seq")?,
        checkpoint_count: row.try_get("checkpoint_count")?,
        budget_low: row.try_get::<i64, _>("budget_low")? != 0,
        next_seat: row.try_get("next_seat")?,
        version: row.try_get("version")?,
    })
}

fn leg_from_row(row: &SqliteRow) -> AppResult<RelayLeg> {
    Ok(RelayLeg {
        task_id: row.try_get("task_id")?,
        leg: row.try_get("leg")?,
        seat_id: row.try_get("seat_id")?,
        member_name: row.try_get("member_name")?,
        started_at: row.try_get("started_at")?,
        ended_at: row.try_get("ended_at")?,
        end_reason: row.try_get("end_reason")?,
        verified: row.try_get("verified")?,
        checkpoint_seq: row.try_get("checkpoint_seq")?,
    })
}

pub async fn load_relay(pool: &SqlitePool, task_id: &str) -> AppResult<Option<RelayRow>> {
    let row = sqlx::query(&format!(
        "SELECT {RELAY_COLS} FROM task_relay WHERE task_id = ?"
    ))
    .bind(task_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(relay_from_row).transpose()
}

pub async fn load_ctx(pool: &SqlitePool, task_id: &str) -> AppResult<Option<RelayCtx>> {
    let Some(row) = load_relay(pool, task_id).await? else {
        return Ok(None);
    };
    let rows = sqlx::query(&format!(
        "SELECT {LEG_COLS} FROM relay_legs WHERE task_id = ? ORDER BY leg DESC LIMIT 3"
    ))
    .bind(task_id)
    .fetch_all(pool)
    .await?;
    let mut legs = Vec::with_capacity(rows.len());
    for row in &rows {
        legs.push(leg_from_row(row)?);
    }
    Ok(Some(RelayCtx { row, legs }))
}

pub async fn load_relay_map(
    pool: &SqlitePool,
    work_id: &str,
) -> AppResult<HashMap<String, RelayCtx>> {
    let rows = sqlx::query(&format!(
        "SELECT {RELAY_COLS} FROM task_relay WHERE work_id = ?"
    ))
    .bind(work_id)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<String, RelayCtx> = HashMap::new();
    for row in &rows {
        let row = relay_from_row(row)?;
        map.insert(
            row.task_id.clone(),
            RelayCtx {
                row,
                legs: Vec::new(),
            },
        );
    }
    if map.is_empty() {
        return Ok(map);
    }
    let leg_rows = sqlx::query(
        "SELECT l.task_id, l.leg, l.seat_id, l.member_name, l.started_at, l.ended_at, l.end_reason, l.verified, l.checkpoint_seq \
         FROM relay_legs l JOIN task_relay r ON r.task_id = l.task_id \
         WHERE r.work_id = ? AND l.ended_at IS NULL",
    )
    .bind(work_id)
    .fetch_all(pool)
    .await?;
    for row in &leg_rows {
        let leg = leg_from_row(row)?;
        if let Some(ctx) = map.get_mut(&leg.task_id) {
            ctx.legs.push(leg);
        }
    }
    Ok(map)
}

fn parse_iso_ms(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|date| date.timestamp_millis())
        .unwrap_or(0)
}

fn iso_from_ms(value: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(value)
        .map(|date| date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(now_iso)
}

fn seat_member(work: &Work, seat_id: &str) -> Option<(String, String)> {
    work.seats
        .iter()
        .find(|seat| seat.id == seat_id)
        .and_then(|seat| seat.member.as_ref())
        .map(|member| (member.id.clone(), member.name.clone()))
}

fn effective_lease_ms(state: &AppState, work: &Work, ctx: &RelayCtx, open: &RelayLeg) -> i64 {
    // A new holder may not have called the API yet after a manual transfer.
    // Preserve the last successful save as a lower bound across process restarts.
    let last_seen = seat_member(work, &open.seat_id)
        .and_then(|(member_id, _)| state.presence_last_seen_ms(&work.id, &member_id))
        .unwrap_or(0)
        .max(parse_iso_ms(&open.started_at))
        .max(
            ctx.row
                .last_checkpoint_at
                .as_deref()
                .map(parse_iso_ms)
                .unwrap_or(0),
        );
    let grace = state.cfg.relay_takeover_grace_ms;
    if let Some(lease_ms) = state.cfg.relay_lease_override_ms {
        return last_seen + lease_ms.max(grace);
    }
    let stored = ctx
        .row
        .lease_until
        .as_deref()
        .map(parse_iso_ms)
        .unwrap_or(0);
    stored.max(last_seen + (ctx.row.lease_minutes * 60_000).max(grace))
}

pub fn is_active_status(status: &str) -> bool {
    matches!(status, "pending" | "in_progress" | "blocked")
}

fn claimable(state: &AppState, work: &Work, task: &Task, ctx: &RelayCtx) -> bool {
    if !ctx.row.enabled || work.archived || !is_active_status(&task.status) {
        return false;
    }
    let Some(open) = ctx.open() else {
        return true;
    };
    now_ms() > effective_lease_ms(state, work, ctx, open)
}

fn checkpoint_due(row: &RelayRow, open: Option<&RelayLeg>, events: &[Event], now: &str) -> bool {
    let Some(open) = open else { return false };
    let now_ms_value = parse_iso_ms(now);
    let started = parse_iso_ms(&open.started_at);
    let last = row
        .last_checkpoint_at
        .as_deref()
        .map(parse_iso_ms)
        .unwrap_or(started)
        .max(started);
    let since_checkpoint = now_ms_value.saturating_sub(last);
    let exec_since = events
        .iter()
        .enumerate()
        .filter(|(index, event)| {
            (*index as i64 + 1) > row.last_checkpoint_seq
                && matches!(event.kind.as_str(), "progress" | "report")
        })
        .count();
    let elapsed = now_ms_value.saturating_sub(started);
    let window_ms = row.window_minutes * 60_000;
    since_checkpoint > row.checkpoint_interval_min * 60_000
        || exec_since >= 5
        || (window_ms > 0 && elapsed * 100 >= window_ms * 90 && since_checkpoint > 10 * 60_000)
}

pub fn relay_view(
    state: &AppState,
    work: &Work,
    task: &Task,
    events: &[Event],
    ctx: &RelayCtx,
    actor: &Actor,
) -> Value {
    let open = ctx.open();
    let now = now_iso();
    let now_ms_value = parse_iso_ms(&now);
    let holder = open.map(|leg| leg.seat_id.clone());
    let (online, last_seen, last_poll) = holder
        .as_deref()
        .and_then(|seat_id| seat_member(work, seat_id))
        .map(|(member_id, _)| state.presence_state(&work.id, &member_id))
        .unwrap_or((false, None, None));
    let leg_started = open.map(|leg| leg.started_at.clone());
    let elapsed_min = leg_started
        .as_deref()
        .map(|value| now_ms_value.saturating_sub(parse_iso_ms(value)) / 60_000)
        .unwrap_or(0);
    let since_checkpoint_min = ctx
        .row
        .last_checkpoint_at
        .as_deref()
        .map(|value| now_ms_value.saturating_sub(parse_iso_ms(value)) / 60_000)
        .or_else(|| {
            leg_started
                .as_deref()
                .map(|value| now_ms_value.saturating_sub(parse_iso_ms(value)) / 60_000)
        })
        .unwrap_or(0);
    let lease_ms = open
        .map(|leg| effective_lease_ms(state, work, ctx, leg))
        .unwrap_or(0);
    let can_claim = claimable(state, work, task, ctx);
    let state_name = if task.status == "closed" {
        "closed"
    } else if matches!(task.status.as_str(), "done" | "failed") {
        "done"
    } else if !ctx.row.enabled {
        "off"
    } else if open.is_none() {
        if ctx.row.leg == 0 {
            "idle"
        } else {
            "handoff"
        }
    } else if can_claim {
        "orphaned"
    } else {
        "running"
    };
    let can_execute = !work.archived && is_active_status(&task.status);
    let next_report = open.filter(|_| can_execute).map(|leg| {
        let last = ctx
            .row
            .last_checkpoint_at
            .as_deref()
            .map(parse_iso_ms)
            .unwrap_or(0);
        iso_from_ms(
            last.max(parse_iso_ms(&leg.started_at)) + ctx.row.checkpoint_interval_min * 60_000,
        )
    });
    let can_take = can_claim
        && matches!(actor.role.as_str(), "worker" | "decision")
        && open.map(|leg| leg.seat_id != actor.seat_id).unwrap_or(true);
    json!({
        "on": ctx.row.enabled,
        "state": state_name,
        "leg": ctx.row.leg,
        "holder": holder,
        "holderName": holder.as_deref().and_then(|seat_id| seat_member(work, seat_id)).map(|(_, name)| name),
        "online": online,
        "lastSeenAt": last_seen,
        "lastPollAt": last_poll,
        "legStartedAt": leg_started,
        "elapsedMin": elapsed_min,
        "windowMinutes": ctx.row.window_minutes,
        "remainingMin": (ctx.row.window_minutes - elapsed_min).max(0),
        "windowEndingSoon": can_execute && open.is_some() && ctx.row.window_minutes - elapsed_min <= 15,
        "checkpointIntervalMin": ctx.row.checkpoint_interval_min,
        "leaseMinutes": ctx.row.lease_minutes,
        "leaseUntil": open.map(|_| iso_from_ms(lease_ms)),
        "lastCheckpointAt": ctx.row.last_checkpoint_at,
        "lastCheckpointAgoMin": since_checkpoint_min,
        "checkpointCount": ctx.row.checkpoint_count,
        "checkpointDue": can_execute && checkpoint_due(&ctx.row, open, events, &now),
        "nextReportBy":next_report,
        "budgetLow": ctx.row.budget_low,
        "nextSeat": ctx.row.next_seat,
        "claimable": can_claim,
        "canTake": can_take,
        "coldStart": open.is_some() && ctx.row.leg > 1 && ctx.row.checkpoint_count == 0,
        "verified": open.and_then(|leg| leg.verified.clone()),
    })
}

fn text_field(value: Option<&Value>, max: usize, what: &str) -> AppResult<String> {
    let raw = match value {
        Some(Value::String(text)) => text.trim().to_string(),
        _ => return Err(AppError::bad_request(format!("请填写{what}。"))),
    };
    if raw.is_empty() {
        return Err(AppError::bad_request(format!("请填写{what}。")));
    }
    if raw.chars().count() > max {
        return Err(AppError::bad_request(format!("{what}最多 {max} 字。")));
    }
    if raw.contains('\0') {
        return Err(AppError::bad_request(format!("{what}不能含控制字符。")));
    }
    Ok(raw)
}

fn short_text(value: Option<&Value>, max: usize, what: &str) -> AppResult<String> {
    text_field(value, max, what)
}

pub fn work_relay_settings(
    value: Option<&Value>,
    fallback: &WorkRelaySettings,
) -> AppResult<WorkRelaySettings> {
    let Some(value) = value else {
        return Ok(fallback.clone());
    };
    let obj = value
        .as_object()
        .ok_or_else(|| AppError::bad_request("relay 必须是 JSON 对象。"))?;
    for key in obj.keys() {
        if ![
            "defaultOn",
            "windowMinutes",
            "checkpointIntervalMin",
            "leaseMinutes",
        ]
        .contains(&key.as_str())
        {
            return Err(AppError::bad_request(
                "relay 只支持 defaultOn、windowMinutes、checkpointIntervalMin 和 leaseMinutes。",
            ));
        }
    }
    let default_on = match obj.get("defaultOn") {
        None => fallback.default_on,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(AppError::bad_request("relay.defaultOn 必须是布尔值。")),
    };
    let number = |key: &str, fallback: i64, min: i64, max: i64, what: &str| -> AppResult<i64> {
        match obj.get(key) {
            None => Ok(fallback),
            Some(Value::Number(value)) => {
                let parsed = value
                    .as_i64()
                    .ok_or_else(|| AppError::bad_request(format!("{what}必须为整数。")))?;
                if !(min..=max).contains(&parsed) {
                    return Err(AppError::bad_request(format!(
                        "{what}应在 {min} 至 {max} 之间。"
                    )));
                }
                Ok(parsed)
            }
            Some(_) => Err(AppError::bad_request(format!("{what}必须为整数。"))),
        }
    };
    Ok(WorkRelaySettings {
        default_on,
        window_minutes: number(
            "windowMinutes",
            fallback.window_minutes,
            30,
            1440,
            "额度窗口",
        )?,
        checkpoint_interval_min: number(
            "checkpointIntervalMin",
            fallback.checkpoint_interval_min,
            1,
            240,
            "蓄力间隔",
        )?,
        lease_minutes: number("leaseMinutes", fallback.lease_minutes, 1, 240, "租约时长")?,
    })
}

fn note_value(body: &Map<String, Value>) -> AppResult<Option<String>> {
    match body.get("note") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.chars().count() > 500 {
                return Err(AppError::bad_request("note 最多 500 字。"));
            }
            Ok(Some(trimmed.to_string()))
        }
        Some(_) => Err(AppError::bad_request("note 必须是文本。")),
    }
}

pub(crate) fn looks_like_secret(text: &str) -> bool {
    if let Some(index) = text.find("Bearer ") {
        let rest = &text[index + 7..];
        let length = rest
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
            .count();
        if length >= 20 {
            return true;
        }
    }
    if let Some(index) = text.find("a.") {
        let rest = &text[index + 2..];
        let head: String = rest.chars().take(36).collect();
        if head.len() == 36
            && head.chars().filter(|c| *c == '-').count() == 4
            && head.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
            && rest.chars().nth(36) == Some('.')
        {
            return true;
        }
    }
    false
}

pub fn validate_checkpoint(value: &Value) -> AppResult<Value> {
    let obj = value
        .as_object()
        .ok_or_else(|| AppError::bad_request("蓄力包必须是 JSON 对象。"))?;
    for key in obj.keys() {
        if !CHECKPOINT_FIELDS.contains(&key.as_str()) {
            return Err(AppError::bad_request(
                "蓄力包含有不支持的字段，请查看 /agent/doc。",
            ));
        }
    }
    let text = text_field(obj.get("text"), 2000, "蓄力摘要")?;

    let plan_raw = obj
        .get("plan")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::bad_request("请填写 plan（计划步骤数组）。"))?;
    if plan_raw.is_empty() || plan_raw.len() > 40 {
        return Err(AppError::bad_request("plan 需要 1 至 40 项。"));
    }
    let mut plan = Vec::with_capacity(plan_raw.len());
    for item in plan_raw {
        let item = item
            .as_object()
            .ok_or_else(|| AppError::bad_request("plan 每项必须是对象。"))?;
        for key in item.keys() {
            if key != "step" && key != "status" {
                return Err(AppError::bad_request("plan 每项只支持 step 和 status。"));
            }
        }
        let step = short_text(item.get("step"), 200, "计划步骤")?;
        let status = item.get("status").and_then(Value::as_str).unwrap_or("todo");
        if !["todo", "doing", "done"].contains(&status) {
            return Err(AppError::bad_request(
                "计划步骤状态须为 todo、doing 或 done。",
            ));
        }
        plan.push(json!({ "step": step, "status": status }));
    }

    let next = text_field(obj.get("next"), 1000, "下一步")?;

    let verify_raw = obj
        .get("verify")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::bad_request("请填写 verify（验证命令数组）。"))?;
    if verify_raw.is_empty() || verify_raw.len() > 10 {
        return Err(AppError::bad_request("verify 需要 1 至 10 项。"));
    }
    let mut verify = Vec::with_capacity(verify_raw.len());
    for item in verify_raw {
        let item = item
            .as_object()
            .ok_or_else(|| AppError::bad_request("verify 每项必须是对象。"))?;
        for key in item.keys() {
            if !["cmd", "result", "at"].contains(&key.as_str()) {
                return Err(AppError::bad_request(
                    "verify 每项只支持 cmd、result 和 at。",
                ));
            }
        }
        let cmd = short_text(item.get("cmd"), 300, "验证命令")?;
        let result = item
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        if !["pass", "fail", "unknown"].contains(&result) {
            return Err(AppError::bad_request(
                "验证结果须为 pass、fail 或 unknown。",
            ));
        }
        let at = item
            .get("at")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(now_iso);
        verify.push(json!({ "cmd": cmd, "result": result, "at": at }));
    }

    let anchors = match obj.get("anchors") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Object(map)) => {
            let mut result = Map::new();
            for key in map.keys() {
                if !["repo", "commit", "dirty", "files", "note"].contains(&key.as_str()) {
                    return Err(AppError::bad_request(
                        "anchors 只支持 repo、commit、dirty、files 和 note。",
                    ));
                }
            }
            if let Some(repo) = map.get("repo") {
                result.insert(
                    "repo".into(),
                    Value::String(short_text(Some(repo), 300, "仓库路径")?),
                );
            }
            if let Some(commit) = map.get("commit") {
                result.insert(
                    "commit".into(),
                    Value::String(short_text(Some(commit), 100, "commit")?),
                );
            }
            if let Some(note) = map.get("note") {
                result.insert(
                    "note".into(),
                    Value::String(text_field(Some(note), 500, "现场说明")?),
                );
            }
            if let Some(dirty) = map.get("dirty") {
                let items = dirty
                    .as_array()
                    .ok_or_else(|| AppError::bad_request("anchors.dirty 必须是数组。"))?;
                if items.len() > 30 {
                    return Err(AppError::bad_request("anchors.dirty 最多 30 项。"));
                }
                let mut list = Vec::with_capacity(items.len());
                for item in items {
                    list.push(Value::String(short_text(Some(item), 300, "脏文件")?));
                }
                result.insert("dirty".into(), Value::Array(list));
            }
            if let Some(files) = map.get("files") {
                let items = files
                    .as_array()
                    .ok_or_else(|| AppError::bad_request("anchors.files 必须是数组。"))?;
                if items.len() > 20 {
                    return Err(AppError::bad_request("anchors.files 最多 20 项。"));
                }
                let mut list = Vec::with_capacity(items.len());
                for item in items {
                    let item = item
                        .as_object()
                        .ok_or_else(|| AppError::bad_request("anchors.files 每项必须是对象。"))?;
                    for key in item.keys() {
                        if key != "name" && key != "sha256" {
                            return Err(AppError::bad_request(
                                "anchors.files 每项只支持 name 和 sha256。",
                            ));
                        }
                    }
                    let name = short_text(item.get("name"), 200, "附件名")?;
                    if crate::state::safe_filename(&name).is_none() {
                        return Err(AppError::bad_request("附件名无效。"));
                    }
                    let sha = short_text(item.get("sha256"), 64, "附件 sha256")?.to_lowercase();
                    if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                        return Err(AppError::bad_request("附件 sha256 无效。"));
                    }
                    list.push(json!({ "name": name, "sha256": sha }));
                }
                result.insert("files".into(), Value::Array(list));
            }
            Value::Object(result)
        }
        Some(_) => return Err(AppError::bad_request("anchors 必须是 JSON 对象。")),
    };

    let risks = match obj.get("risks") {
        None | Some(Value::Null) => String::new(),
        Some(value) => text_field(Some(value), 2000, "风险说明")?,
    };
    let questions = match obj.get("questions") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            if items.len() > 20 {
                return Err(AppError::bad_request("questions 最多 20 项。"));
            }
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                list.push(Value::String(short_text(Some(item), 300, "待决问题")?));
            }
            list
        }
        Some(_) => return Err(AppError::bad_request("questions 必须是数组。")),
    };
    let budget = match obj.get("budget") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Object(map)) => {
            for key in map.keys() {
                if key != "note" {
                    return Err(AppError::bad_request("budget 只支持 note。"));
                }
            }
            json!({ "note": short_text(map.get("note"), 300, "额度说明")? })
        }
        Some(_) => return Err(AppError::bad_request("budget 必须是 JSON 对象。")),
    };

    let mut result = Map::new();
    result.insert("text".into(), Value::String(text));
    result.insert("plan".into(), Value::Array(plan));
    result.insert("next".into(), Value::String(next));
    result.insert("verify".into(), Value::Array(verify));
    if !anchors.is_null() {
        result.insert("anchors".into(), anchors);
    }
    if !risks.is_empty() {
        result.insert("risks".into(), Value::String(risks));
    }
    if !questions.is_empty() {
        result.insert("questions".into(), Value::Array(questions));
    }
    if !budget.is_null() {
        result.insert("budget".into(), budget);
    }
    let result = Value::Object(result);
    let encoded = serde_json::to_string(&result)?;
    if encoded.len() > 16 * 1024 {
        return Err(AppError::payload_too_large("蓄力包不能超过 16 KB。"));
    }
    if looks_like_secret(&encoded) {
        return Err(AppError::bad_request(
            "蓄力包疑似包含凭据。请移除 token，改把文件放到本 Work 文件通道。",
        ));
    }
    Ok(result)
}

async fn verify_anchor_files(state: &AppState, work_id: &str, checkpoint: &Value) -> AppResult<()> {
    let Some(files) = checkpoint
        .get("anchors")
        .and_then(|anchors| anchors.get("files"))
        .and_then(Value::as_array)
    else {
        return Ok(());
    };
    for file in files {
        let name = file.get("name").and_then(Value::as_str).unwrap_or("");
        let sha = file.get("sha256").and_then(Value::as_str).unwrap_or("");
        let stored: Option<String> =
            sqlx::query_scalar("SELECT sha256 FROM files WHERE work_id = ? AND name = ?")
                .bind(work_id)
                .bind(name)
                .fetch_optional(&state.db)
                .await?;
        let stored = stored.ok_or_else(|| {
            AppError::bad_request(format!(
                "蓄力包引用的附件不存在：{name}。请先上传到本 Work 文件通道。"
            ))
        })?;
        if stored != sha {
            return Err(AppError::bad_request(format!(
                "附件 {name} 的 sha256 与文件通道不一致。"
            )));
        }
    }
    Ok(())
}

pub(crate) fn relay_event(
    actor: &Actor,
    round: i64,
    kind: &str,
    text: String,
    meta: Option<Value>,
    now: &str,
) -> Event {
    Event {
        id: Uuid::new_v4().to_string(),
        member_id: actor.id.clone(),
        author: actor.name.clone(),
        role: actor.role.clone(),
        seat_id: actor.seat_id.clone(),
        round,
        kind: kind.to_string(),
        text,
        meta,
        created_at: now.to_string(),
        ..Default::default()
    }
}

pub(crate) async fn insert_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    work_id: &str,
    task_id: &str,
    event: &Event,
) -> AppResult<i64> {
    let seq: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) + 1 FROM task_events WHERE task_id = ?")
            .bind(task_id)
            .fetch_one(&mut **tx)
            .await?;
    sqlx::query("INSERT INTO task_events (id, work_id, task_id, seq, type, member_id, author, role, seat_id, round, text, verdict, from_status, to_status, target, reply_to, meta, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(&event.id)
        .bind(work_id)
        .bind(task_id)
        .bind(seq)
        .bind(&event.kind)
        .bind(&event.member_id)
        .bind(&event.author)
        .bind(&event.role)
        .bind(&event.seat_id)
        .bind(event.round)
        .bind(&event.text)
        .bind(&event.verdict)
        .bind(&event.from)
        .bind(&event.to)
        .bind(&event.target)
        .bind(&event.reply_to)
        .bind(event.meta.as_ref().map(|value| value.to_string()))
        .bind(&event.created_at)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE tasks SET event_count = ?, updated_at = ? WHERE id = ?")
        .bind(seq)
        .bind(&event.created_at)
        .bind(task_id)
        .execute(&mut **tx)
        .await?;
    Ok(seq)
}

pub async fn init_task_relay(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    work: &Work,
    task: &Task,
    actor: &Actor,
    now: &str,
) -> AppResult<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO task_relay (task_id, work_id, enabled, enabled_at, enabled_by, window_minutes, checkpoint_interval_min, lease_minutes) VALUES (?, ?, 1, ?, ?, ?, ?, ?)",
    )
    .bind(&task.id)
    .bind(&work.id)
    .bind(now)
    .bind(&actor.seat_id)
    .bind(work.relay.window_minutes)
    .bind(work.relay.checkpoint_interval_min)
    .bind(work.relay.lease_minutes)
    .execute(&mut **tx)
    .await?;
    let event = relay_event(
        actor,
        task.round,
        "relay",
        format!(
            "已开启蓄力接力（团队默认）：窗口 {} 分钟，每 {} 分钟蓄力，租约 {} 分钟",
            work.relay.window_minutes, work.relay.checkpoint_interval_min, work.relay.lease_minutes
        ),
        Some(json!({ "action": "enable", "source": "work-default" })),
        now,
    );
    insert_event(tx, &work.id, &task.id, &event).await?;
    Ok(())
}

fn require_active(work: &Work, task: &Task) -> AppResult<()> {
    if work.archived {
        return Err(AppError::conflict("Work 已归档，仅可查看。"));
    }
    if task.status == "paused" {
        return Err(AppError::conflict("任务已暂停，请等待管理员恢复。"));
    }
    if crate::workflow::TERMINAL.contains(&task.status.as_str()) {
        return Err(AppError::conflict("任务已结束，仅允许查看。"));
    }
    Ok(())
}

fn require_holder(task: &Task, actor: &Actor, ctx: &RelayCtx) -> AppResult<()> {
    let open = ctx
        .open()
        .ok_or_else(|| AppError::conflict("当前没有进行中的棒次，请先接棒。"))?;
    if open.seat_id != actor.seat_id || task.owner != actor.seat_id {
        return Err(AppError::conflict(format!(
            "接力棒不在当前席位，持棒者是 {}。",
            open.member_name
        )));
    }
    Ok(())
}

fn role_can_hold(actor: &Actor) -> bool {
    matches!(actor.role.as_str(), "worker" | "decision")
}

fn last_exec_seq(events: &[Event]) -> i64 {
    events
        .iter()
        .enumerate()
        .filter(|(_, event)| matches!(event.kind.as_str(), "progress" | "report"))
        .map(|(index, _)| index as i64 + 1)
        .max()
        .unwrap_or(0)
}

struct LegStart<'a> {
    receipt: Option<&'a Value>,
    verified: Option<&'a str>,
    note: Option<&'a str>,
    forced: bool,
}

async fn start_leg(
    state: &AppState,
    work: &Work,
    task: &Task,
    actor: &Actor,
    ctx: &RelayCtx,
    options: LegStart<'_>,
    now: &str,
) -> AppResult<()> {
    let mut tx = state.db.begin().await?;
    insert_leg(&mut tx, work, task, actor, ctx, options, now).await?;
    tx.commit().await?;
    Ok(())
}

// Only used after the same eligibility checks as /next, under the Work lock.
// The invitation, seat, first execution and history entry commit together.
pub(crate) async fn start_claimed_leg(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    work: &Work,
    task: &Task,
    actor: &Actor,
    ctx: &RelayCtx,
    now: &str,
) -> AppResult<()> {
    if ctx.row.leg != 0 || ctx.open().is_some() {
        return Err(AppError::conflict(
            "任务已有执行记录，请通过 /api/agent/next 核对后接手。",
        ));
    }
    let receipt = json!({"id": Uuid::new_v4().to_string(), "source":"claim"});
    insert_leg(
        tx,
        work,
        task,
        actor,
        ctx,
        LegStart {
            receipt: Some(&receipt),
            verified: None,
            note: Some("首次加入并开始执行"),
            forced: false,
        },
        now,
    )
    .await
}

async fn insert_leg(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    work: &Work,
    task: &Task,
    actor: &Actor,
    ctx: &RelayCtx,
    options: LegStart<'_>,
    now: &str,
) -> AppResult<()> {
    let old_holder = ctx.open().cloned();
    let settings = &work.relay;
    let reason = if options.forced { "forced" } else { "expired" };
    let verified = options.verified;
    let leg = ctx.row.leg + 1;
    let lease_until = iso_from_ms(parse_iso_ms(now) + settings.lease_minutes * 60_000);
    if let Some(old) = &old_holder {
        sqlx::query("UPDATE relay_legs SET ended_at = ?, end_reason = ?, checkpoint_seq = ? WHERE task_id = ? AND leg = ?")
            .bind(now)
            .bind(reason)
            .bind(ctx.row.last_checkpoint_seq)
            .bind(&task.id)
            .bind(old.leg)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query("INSERT INTO relay_legs (task_id, leg, seat_id, member_name, started_at, verified) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(&task.id)
        .bind(leg)
        .bind(&actor.seat_id)
        .bind(&actor.name)
        .bind(now)
        .bind(verified)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "UPDATE task_relay SET enabled = 1, window_minutes = ?, checkpoint_interval_min = ?, lease_minutes = ?, leg = ?, leg_started_at = ?, lease_until = ?, budget_low = 0, next_seat = NULL, version = version + 1 WHERE task_id = ?",
    )
    .bind(settings.window_minutes)
    .bind(settings.checkpoint_interval_min)
    .bind(settings.lease_minutes)
    .bind(leg)
    .bind(now)
    .bind(&lease_until)
    .bind(&task.id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE tasks SET owner = ?, updated_at = ? WHERE id = ?")
        .bind(&actor.seat_id)
        .bind(now)
        .bind(&task.id)
        .execute(&mut **tx)
        .await?;
    let from = old_holder
        .map(|leg| format!("，接管自 {}", leg.member_name))
        .unwrap_or_default();
    let verify_text = match verified {
        Some("ok") => "；现场校验通过",
        Some("failed") => "；现场校验未通过",
        _ => "",
    };
    let note_text = options
        .note
        .filter(|value| !value.trim().is_empty())
        .map(|value| format!("；说明：{}", value.trim()))
        .unwrap_or_default();
    let suggestion_text = ctx
        .row
        .next_seat
        .as_deref()
        .filter(|seat| *seat != actor.seat_id)
        .map(|seat| format!("；未按建议顺位（建议 {seat}）"))
        .unwrap_or_default();
    let event = relay_event(
        actor,
        task.round,
        "relay",
        format!(
            "第 {leg} 棒开始：{}（{}）{from}{verify_text}{note_text}{suggestion_text}",
            actor.name, actor.seat_id
        ),
        Some(json!({
            "leg": leg,
            "action": "take",
            "seatId": actor.seat_id,
            "verified": verified,
            "receipt": options.receipt,
        })),
        now,
    );
    insert_event(tx, &work.id, &task.id, &event).await?;
    sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&work.id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn enable(
    state: &AppState,
    work: &Work,
    task: &Task,
    actor: &Actor,
    body: &Map<String, Value>,
    now: &str,
) -> AppResult<()> {
    if !matches!(actor.role.as_str(), "decision" | "admin") {
        return Err(AppError::forbidden("仅决策席或管理员可以开启接力模式。"));
    }
    if work.is_long_task() {
        return Err(AppError::conflict("长任务默认开启接力，无需手动开启。"));
    }
    require_active(work, task)?;
    if !is_active_status(&task.status) {
        return Err(AppError::conflict(
            "任务已进入评审或决策阶段，不需要开启蓄力接力。",
        ));
    }
    let number = |key: &str, fallback: i64, min: i64, max: i64, what: &str| -> AppResult<i64> {
        match body.get(key) {
            None => Ok(fallback),
            Some(Value::Number(value)) => {
                let parsed = value
                    .as_i64()
                    .ok_or_else(|| AppError::bad_request(format!("{what}必须为整数。")))?;
                if !(min..=max).contains(&parsed) {
                    return Err(AppError::bad_request(format!(
                        "{what}应在 {min} 至 {max} 之间。"
                    )));
                }
                Ok(parsed)
            }
            Some(_) => Err(AppError::bad_request(format!("{what}必须为整数。"))),
        }
    };
    let existing = load_relay(&state.db, &task.id).await?;
    let window = number(
        "windowMinutes",
        existing
            .as_ref()
            .map(|row| row.window_minutes)
            .unwrap_or(300),
        30,
        1440,
        "额度窗口",
    )?;
    let interval = number(
        "checkpointIntervalMin",
        existing
            .as_ref()
            .map(|row| row.checkpoint_interval_min)
            .unwrap_or(25),
        1,
        240,
        "蓄力间隔",
    )?;
    let lease = number(
        "leaseMinutes",
        existing.as_ref().map(|row| row.lease_minutes).unwrap_or(30),
        1,
        240,
        "租约时长",
    )?;
    let mut tx = state.db.begin().await?;
    if existing.is_some() {
        sqlx::query("UPDATE task_relay SET enabled = 1, window_minutes = ?, checkpoint_interval_min = ?, lease_minutes = ?, version = version + 1 WHERE task_id = ?")
            .bind(window)
            .bind(interval)
            .bind(lease)
            .bind(&task.id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("INSERT INTO task_relay (task_id, work_id, enabled, enabled_at, enabled_by, window_minutes, checkpoint_interval_min, lease_minutes) VALUES (?, ?, 1, ?, ?, ?, ?, ?)")
            .bind(&task.id)
            .bind(&work.id)
            .bind(now)
            .bind(&actor.seat_id)
            .bind(window)
            .bind(interval)
            .bind(lease)
            .execute(&mut *tx)
            .await?;
    }
    let event = relay_event(
        actor,
        task.round,
        "relay",
        format!("已开启蓄力接力：窗口 {window} 分钟，每 {interval} 分钟蓄力，租约 {lease} 分钟"),
        Some(
            json!({ "action": "enable", "windowMinutes": window, "checkpointIntervalMin": interval, "leaseMinutes": lease }),
        ),
        now,
    );
    insert_event(&mut tx, &work.id, &task.id, &event).await?;
    sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&work.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn take(
    state: &AppState,
    work: &Work,
    task: &Task,
    ctx: &RelayCtx,
    actor: &Actor,
    body: &Map<String, Value>,
    receipt: Option<&Value>,
) -> AppResult<()> {
    let now = now_iso();
    let now = now.as_str();
    if !role_can_hold(actor) {
        return Err(AppError::forbidden("只有执行席或决策席可以接棒。"));
    }
    require_active(work, task)?;
    if !is_active_status(&task.status) {
        return Err(AppError::conflict(
            "任务已进入评审或决策阶段，不需要再接棒。",
        ));
    }
    if !ctx.row.enabled {
        return Err(AppError::conflict("当前任务未开启蓄力接力模式。"));
    }
    let verified = match body.get("verify").and_then(Value::as_str) {
        None => None,
        Some(value) if ["ok", "failed"].contains(&value) => Some(value),
        Some(_) => return Err(AppError::bad_request("verify 只能是 ok 或 failed。")),
    };
    let note = note_value(body)?;
    let require_cold_start_note = || -> AppResult<()> {
        if ctx.row.checkpoint_count == 0 && ctx.row.leg > 0 && note.is_none() {
            return Err(AppError::bad_request(
                "上一棒没有留下蓄力包，接棒时必须用 note 说明你确认过的现场状态。",
            ));
        }
        Ok(())
    };
    if let Some(open) = ctx.open() {
        if open.seat_id == actor.seat_id && task.owner == actor.seat_id {
            let lease_until = iso_from_ms(parse_iso_ms(now) + ctx.row.lease_minutes * 60_000);
            sqlx::query("UPDATE task_relay SET lease_until = ?, budget_low = 0, version = version + 1 WHERE task_id = ?")
                .bind(&lease_until)
                .bind(&task.id)
                .execute(&state.db)
                .await?;
            if let Some(verified) = verified {
                sqlx::query("UPDATE relay_legs SET verified = ? WHERE task_id = ? AND leg = ?")
                    .bind(verified)
                    .bind(&task.id)
                    .bind(open.leg)
                    .execute(&state.db)
                    .await?;
            }
            return Ok(());
        }
        if !claimable(state, work, task, ctx) {
            let lease_until = iso_from_ms(effective_lease_ms(state, work, ctx, open));
            return Err(AppError::conflict(format!(
                "接力棒仍由 {} 持有，租约到 {}。请等对方交棒或租约过期后再接。",
                open.member_name, lease_until
            )));
        }
        require_cold_start_note()?;
        start_leg(
            state,
            work,
            task,
            actor,
            ctx,
            LegStart {
                receipt,
                verified,
                note: note.as_deref(),
                forced: false,
            },
            now,
        )
        .await?;
        return Ok(());
    }
    require_cold_start_note()?;
    // 按建议顺位接棒时不做限制，会在棒次事件里标注。
    start_leg(
        state,
        work,
        task,
        actor,
        ctx,
        LegStart {
            receipt,
            verified,
            note: note.as_deref(),
            forced: false,
        },
        now,
    )
    .await
}

async fn checkpoint(
    state: &AppState,
    work: &Work,
    task: &Task,
    ctx: &RelayCtx,
    actor: &Actor,
    body: &Map<String, Value>,
    now: &str,
) -> AppResult<()> {
    require_active(work, task)?;
    require_holder(task, actor, ctx)?;
    if !is_active_status(&task.status) {
        return Err(AppError::conflict(
            "任务已进入评审或决策阶段，不需要再蓄力。",
        ));
    }
    let append = body
        .get("append")
        .and_then(Value::as_object)
        .ok_or_else(|| AppError::bad_request("请用 append 提交蓄力包。"))?;
    let payload = validate_checkpoint(&Value::Object(append.clone()))?;
    verify_anchor_files(state, &work.id, &payload).await?;
    let text = payload
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let event = relay_event(actor, task.round, "checkpoint", text, Some(payload), now);
    let mut tx = state.db.begin().await?;
    let seq = insert_event(&mut tx, &work.id, &task.id, &event).await?;
    sqlx::query("UPDATE task_relay SET last_checkpoint_at = ?, last_checkpoint_seq = ?, checkpoint_count = checkpoint_count + 1, budget_low = 0, version = version + 1 WHERE task_id = ?")
        .bind(now)
        .bind(seq)
        .bind(&task.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&work.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

async fn drop_baton(
    state: &AppState,
    work: &Work,
    task: &Task,
    ctx: &RelayCtx,
    actor: &Actor,
    body: &Map<String, Value>,
    now: &str,
) -> AppResult<()> {
    require_active(work, task)?;
    require_holder(task, actor, ctx)?;
    let events = load_events(&state.db, &task.id).await?;
    let open = ctx.open().expect("holder checked");
    let reason = match body.get("reason").and_then(Value::as_str) {
        None => "handoff".to_string(),
        Some(value) if ["quota", "handoff", "blocked"].contains(&value) => value.to_string(),
        Some(_) => {
            return Err(AppError::bad_request(
                "reason 只能是 quota、handoff 或 blocked。",
            ))
        }
    };
    let next_seat = match body.get("nextSeat") {
        None => None,
        Some(Value::String(value)) => {
            let exists = work.seats.iter().any(|seat| {
                seat.id == *value && matches!(seat.role.as_str(), "worker" | "decision")
            });
            if !exists {
                return Err(AppError::bad_request(
                    "nextSeat 必须是本 Work 的执行席或决策席。",
                ));
            }
            Some(value.clone())
        }
        Some(_) => return Err(AppError::bad_request("nextSeat 必须是席位 ID。")),
    };
    let exec_seq = last_exec_seq(&events);
    if exec_seq > ctx.row.last_checkpoint_seq && ctx.row.checkpoint_count == 0 {
        return Err(AppError::conflict(
            "本棒已有执行记录但没有蓄力包。请先提交 checkpoint（含 plan、next、verify）再交棒。",
        ));
    }
    if exec_seq > ctx.row.last_checkpoint_seq && ctx.row.checkpoint_count > 0 {
        return Err(AppError::conflict(
            "上一份蓄力包早于本棒最新的执行记录。请先补一份 checkpoint 再交棒。",
        ));
    }
    let note = note_value(body)?.unwrap_or_default();
    let next_step = latest_checkpoint(&events)
        .and_then(|event| event.meta.as_ref())
        .and_then(|meta| meta.get("next"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let reason_text = match reason.as_str() {
        "quota" => "额度耗尽",
        "blocked" => "遇到阻塞",
        _ => "主动交棒",
    };
    let event = relay_event(
        actor,
        task.round,
        "relay",
        format!(
            "第 {} 棒结束：{} 交棒（{reason_text}）{}",
            open.leg,
            actor.name,
            if note.is_empty() {
                String::new()
            } else {
                format!("；说明：{note}")
            }
        ),
        Some(json!({
            "action": "drop",
            "leg": open.leg,
            "reason": reason,
            "nextSeat": next_seat,
            "next": next_step,
        })),
        now,
    );
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE relay_legs SET ended_at = ?, end_reason = ?, checkpoint_seq = ? WHERE task_id = ? AND leg = ?")
        .bind(now)
        .bind(&reason)
        .bind(ctx.row.last_checkpoint_seq)
        .bind(&task.id)
        .bind(open.leg)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE task_relay SET lease_until = ?, next_seat = ?, budget_low = 0, version = version + 1 WHERE task_id = ?")
        .bind(now)
        .bind(&next_seat)
        .bind(&task.id)
        .execute(&mut *tx)
        .await?;
    insert_event(&mut tx, &work.id, &task.id, &event).await?;
    sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&work.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

async fn wrapup(
    state: &AppState,
    work: &Work,
    task: &Task,
    ctx: &RelayCtx,
    actor: &Actor,
    body: &Map<String, Value>,
    now: &str,
) -> AppResult<()> {
    require_active(work, task)?;
    require_holder(task, actor, ctx)?;
    let note = note_value(body)?.unwrap_or_default();
    sqlx::query("UPDATE task_relay SET budget_low = 1, version = version + 1 WHERE task_id = ?")
        .bind(&task.id)
        .execute(&state.db)
        .await?;
    if !note.is_empty() {
        let event = relay_event(
            actor,
            task.round,
            "relay",
            format!("额度告急：{note}"),
            Some(json!({ "action": "wrapup" })),
            now,
        );
        let mut tx = state.db.begin().await?;
        insert_event(&mut tx, &work.id, &task.id, &event).await?;
        sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(&work.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    Ok(())
}

async fn force(
    state: &AppState,
    work: &Work,
    task: &Task,
    ctx: &RelayCtx,
    actor: &Actor,
    body: &Map<String, Value>,
    now: &str,
) -> AppResult<()> {
    if !matches!(actor.role.as_str(), "decision" | "admin") {
        return Err(AppError::forbidden("仅决策席或管理员可以强制换棒。"));
    }
    require_active(work, task)?;
    let target = match body.get("toSeat").and_then(Value::as_str) {
        Some(value) => value.to_string(),
        None if actor.role == "decision" => actor.seat_id.clone(),
        None => {
            return Err(AppError::bad_request(
                "管理员强制换棒时必须用 toSeat 指定目标席位。",
            ))
        }
    };
    let seat = work
        .seats
        .iter()
        .find(|seat| seat.id == target)
        .ok_or_else(|| AppError::bad_request("目标席位不在本 Work。"))?;
    if !matches!(seat.role.as_str(), "worker" | "decision") {
        return Err(AppError::bad_request("目标席位必须是执行席或决策席。"));
    }
    if seat.member.is_none() {
        return Err(AppError::conflict("目标席位尚未认领，无法接棒。"));
    }
    let target_name = seat
        .member
        .as_ref()
        .map(|member| member.name.clone())
        .unwrap_or_else(|| seat.label.clone());
    let target_actor = Actor {
        id: seat
            .member
            .as_ref()
            .map(|member| member.id.clone())
            .unwrap_or_default(),
        name: target_name,
        role: seat.role.clone(),
        seat_id: seat.id.clone(),
    };
    let note = note_value(body)?.unwrap_or_default();
    let open = ctx.open();
    let old_name = open.map(|leg| leg.member_name.clone());
    start_leg(
        state,
        work,
        task,
        &target_actor,
        ctx,
        LegStart {
            receipt: None,
            verified: None,
            note: if note.is_empty() {
                None
            } else {
                Some(note.as_str())
            },
            forced: true,
        },
        now,
    )
    .await?;
    let event = relay_event(
        actor,
        task.round,
        "relay",
        format!(
            "强制换棒：{} → {}{}",
            old_name.unwrap_or_else(|| "空闲".into()),
            target_actor.name,
            if note.is_empty() {
                String::new()
            } else {
                format!("；说明：{note}")
            }
        ),
        Some(json!({ "action": "force", "toSeat": target_actor.seat_id })),
        now,
    );
    let mut tx = state.db.begin().await?;
    insert_event(&mut tx, &work.id, &task.id, &event).await?;
    tx.commit().await?;
    Ok(())
}

async fn disable(
    state: &AppState,
    work: &Work,
    task: &Task,
    ctx: &RelayCtx,
    actor: &Actor,
    now: &str,
) -> AppResult<()> {
    if !matches!(actor.role.as_str(), "decision" | "admin") {
        return Err(AppError::forbidden("仅决策席或管理员可以关闭接力模式。"));
    }
    if work.is_long_task() {
        return Err(AppError::conflict("长任务不能关闭接力。"));
    }
    let mut tx = state.db.begin().await?;
    if let Some(open) = ctx.open() {
        sqlx::query("UPDATE relay_legs SET ended_at = ?, end_reason = ?, checkpoint_seq = ? WHERE task_id = ? AND leg = ?")
            .bind(now)
            .bind("close")
            .bind(ctx.row.last_checkpoint_seq)
            .bind(&task.id)
            .bind(open.leg)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE task_relay SET enabled = 0, lease_until = ?, version = version + 1 WHERE task_id = ?")
        .bind(now)
        .bind(&task.id)
        .execute(&mut *tx)
        .await?;
    let event = relay_event(
        actor,
        task.round,
        "relay",
        "已关闭蓄力接力模式".into(),
        Some(json!({ "action": "disable" })),
        now,
    );
    insert_event(&mut tx, &work.id, &task.id, &event).await?;
    sqlx::query("UPDATE works SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&work.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn action(
    state: &AppState,
    work: &Work,
    actor: &Actor,
    body: &Map<String, Value>,
    now: &str,
) -> AppResult<Value> {
    if !work.is_long_task() {
        return Err(AppError::conflict(
            "长任务模式未开启；普通 Work 不支持接力。",
        ));
    }
    crate::workflow::fields(body, BODY_FIELDS)?;
    let task_id = body
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
    let action = body
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::bad_request("请提供 action。"))?;
    if ![
        "enable",
        "take",
        "checkpoint",
        "drop",
        "wrapup",
        "force",
        "disable",
    ]
    .contains(&action)
    {
        return Err(AppError::bad_request("接力操作无效。"));
    }

    // 调用方（agent_dispatch）已经按 Work 串行加锁，这里不再重复加锁。
    let work = crate::db::load_work_strict(state, &work.id).await?;
    let task = load_task(&state.db, &work.id, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
    let mut ctx = load_ctx(&state.db, &task.id).await?;

    match action {
        "enable" => enable(state, &work, &task, actor, body, now).await?,
        "take" => {
            let Some(current) = ctx.as_ref() else {
                return Err(AppError::conflict("当前任务未开启蓄力接力模式。"));
            };
            take(state, &work, &task, current, actor, body, None).await?
        }
        "checkpoint" => {
            let Some(current) = ctx.as_ref() else {
                return Err(AppError::conflict("当前任务未开启蓄力接力模式。"));
            };
            checkpoint(state, &work, &task, current, actor, body, now).await?
        }
        "drop" => {
            let Some(current) = ctx.as_ref() else {
                return Err(AppError::conflict("当前任务未开启蓄力接力模式。"));
            };
            drop_baton(state, &work, &task, current, actor, body, now).await?
        }
        "wrapup" => {
            let Some(current) = ctx.as_ref() else {
                return Err(AppError::conflict("当前任务未开启蓄力接力模式。"));
            };
            wrapup(state, &work, &task, current, actor, body, now).await?
        }
        "force" => {
            let Some(current) = ctx.as_ref() else {
                return Err(AppError::conflict("当前任务未开启蓄力接力模式。"));
            };
            force(state, &work, &task, current, actor, body, now).await?
        }
        "disable" => {
            let Some(current) = ctx.as_ref() else {
                return Ok(json!({ "ok": true }));
            };
            disable(state, &work, &task, current, actor, now).await?
        }
        _ => unreachable!(),
    }

    let task = load_task(&state.db, &work.id, &task.id)
        .await?
        .ok_or_else(|| AppError::not_found("当前 Work 中没有这个任务。"))?;
    let events = load_events(&state.db, &task.id).await?;
    ctx = load_ctx(&state.db, &task.id).await?;
    let mut payload = Map::new();
    payload.insert(
        "task".into(),
        crate::workflow::task_view(
            &task,
            &events,
            actor,
            work.archived,
            false,
            work.is_long_task(),
        ),
    );
    if let Some(ctx) = ctx.as_ref() {
        let view = payload.get_mut("task").expect("inserted task");
        crate::checklist::attach(state, &work, &task, &events, ctx, actor, view).await?;
        let relay = view["relay"].clone();
        payload.insert("relay".into(), relay);
        if matches!(action, "take" | "drop" | "wrapup" | "force") {
            payload.insert(
                "handoff".into(),
                Value::String(crate::checklist::handoff(
                    &crate::checklist::next(state, &work, actor).await?,
                )),
            );
        }
    } else {
        payload.insert("relay".into(), Value::Null);
    }
    state.notify_work(&work.id, json!({ "type": "relay", "taskId": task.id }));
    Ok(Value::Object(payload))
}

fn latest_checkpoint(events: &[Event]) -> Option<&Event> {
    events
        .iter()
        .rev()
        .find(|event| event.kind == "checkpoint" && event.meta.is_some())
}

pub async fn sync_leg_with_status(
    state: &AppState,
    task_id: &str,
    status: &str,
    now: &str,
) -> AppResult<()> {
    if is_active_status(status) || status == "paused" {
        return Ok(());
    }
    let Some(ctx) = load_ctx(&state.db, task_id).await? else {
        return Ok(());
    };
    let Some(open) = ctx.open() else {
        return Ok(());
    };
    let reason = if crate::workflow::TERMINAL.contains(&status) {
        "done"
    } else {
        "handoff"
    };
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE relay_legs SET ended_at = ?, end_reason = ?, checkpoint_seq = ? WHERE task_id = ? AND leg = ?")
        .bind(now)
        .bind(reason)
        .bind(ctx.row.last_checkpoint_seq)
        .bind(task_id)
        .bind(open.leg)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE task_relay SET lease_until = ?, version = version + 1 WHERE task_id = ?")
        .bind(now)
        .bind(task_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn open_leg_for_task(state: &AppState, task_id: &str) -> AppResult<bool> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM relay_legs WHERE task_id = ? AND ended_at IS NULL",
    )
    .bind(task_id)
    .fetch_one(&state.db)
    .await?;
    Ok(count > 0)
}

pub async fn relay_enabled(state: &AppState, task_id: &str) -> AppResult<bool> {
    Ok(load_relay(&state.db, task_id)
        .await?
        .map(|row| row.enabled)
        .unwrap_or(false))
}
