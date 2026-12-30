use crate::db::load_files;
use crate::error::{AppError, AppResult};
use crate::model::{Actor, Event, Task, Work, WorkFile};
use crate::state::AppState;
use crate::workflow;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{Row, SqlitePool};
use std::collections::{BTreeMap, HashMap, HashSet};

const MAX_ITEMS: usize = 100;
const MAX_TITLE: usize = 200;
const MAX_CRITERION: usize = 2000;
const MAX_RESPONSE: usize = 8000;
const MAX_EVIDENCE: usize = 20;
const MAX_ID: usize = 64;

fn ensure(cond: bool, status: StatusCode, message: impl Into<String>) -> AppResult<()> {
    workflow::check(cond, status, &message.into())
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EvidenceRecord {
    pub kind: String,
    pub name: Option<String>,
    pub sha256: Option<String>,
    pub bytes: Option<i64>,
    pub task_id: Option<String>,
    pub uploaded_at: Option<String>,
    pub event_id: Option<String>,
    pub event_type: Option<String>,
    pub event_round: Option<i64>,
    pub event_seat: Option<String>,
    pub note: Option<String>,
    pub self_report: Option<bool>,
    pub source_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ResponseRecord {
    pub text: String,
    pub evidence: Vec<EvidenceRecord>,
    pub event_id: String,
    pub round: i64,
    pub seat_id: String,
    pub author: String,
    pub at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewComment {
    pub event_id: String,
    pub seat_id: String,
    pub author: String,
    pub at: String,
    pub verdict: Option<String>,
    pub comment: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DecisionRecord {
    pub verdict: String,
    pub reason: String,
    pub event_id: String,
    pub seat_id: String,
    pub author: String,
    pub at: String,
    pub round: i64,
    pub standard_version: i64,
    pub criterion: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RoundRecord {
    pub round: i64,
    pub status: String,
    pub required: bool,
    pub carried: bool,
    pub carried_from_round: Option<i64>,
    pub response: Option<ResponseRecord>,
    pub review_comments: Vec<ReviewComment>,
    pub decision: Option<DecisionRecord>,
}

impl RoundRecord {
    fn pending(round: i64) -> Self {
        Self {
            round,
            status: "pending".into(),
            required: true,
            carried: false,
            carried_from_round: None,
            response: None,
            review_comments: Vec::new(),
            decision: None,
        }
    }
    fn carried(round: i64, from_round: i64) -> Self {
        Self {
            round,
            status: "passed".into(),
            required: false,
            carried: true,
            carried_from_round: Some(from_round),
            response: None,
            review_comments: Vec::new(),
            decision: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ChecklistItem {
    pub id: String,
    pub title: String,
    pub criterion: String,
    pub active: bool,
    pub standard_version: i64,
    pub standard_changed_at: Option<String>,
    pub standard_changed_by: Option<String>,
    pub standard_change_reason: Option<String>,
    pub cancelled_at: Option<String>,
    pub cancelled_by: Option<String>,
    pub cancel_reason: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub rounds: BTreeMap<i64, RoundRecord>,
    pub superseded: Vec<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ChecklistStore {
    pub schema: i64,
    pub revision: i64,
    pub updated_at: String,
    pub items: Vec<ChecklistItem>,
}

pub async fn load(pool: &SqlitePool, task_id: &str) -> AppResult<Option<ChecklistStore>> {
    let row = sqlx::query("SELECT data FROM collab_task_checklists WHERE task_id = ?")
        .bind(task_id)
        .fetch_optional(pool)
        .await?;
    match row {
        Some(row) => {
            let raw: String = row.try_get("data")?;
            Ok(Some(serde_json::from_str(&raw)?))
        }
        None => Ok(None),
    }
}

pub async fn load_map(
    pool: &SqlitePool,
    work_id: &str,
) -> AppResult<HashMap<String, ChecklistStore>> {
    let rows = sqlx::query("SELECT task_id, data FROM collab_task_checklists WHERE work_id = ?")
        .bind(work_id)
        .fetch_all(pool)
        .await?;
    let mut map = HashMap::new();
    for row in rows {
        let task_id: String = row.try_get("task_id")?;
        let raw: String = row.try_get("data")?;
        map.insert(task_id, serde_json::from_str(&raw)?);
    }
    Ok(map)
}

pub fn encode(store: &ChecklistStore) -> AppResult<String> {
    Ok(serde_json::to_string(store)?)
}

fn id_value(value: Option<&Value>, what: &str) -> AppResult<String> {
    let raw = match value {
        Some(Value::String(text)) => text.trim().to_string(),
        _ => return Err(AppError::bad_request(format!("请填写{what}。"))),
    };
    if raw.is_empty() || raw.chars().count() > MAX_ID || raw.chars().any(char::is_control) {
        return Err(AppError::bad_request(format!(
            "{what}须为 1–{MAX_ID} 个字符且不含控制字符。"
        )));
    }
    Ok(raw)
}

fn text_value(value: Option<&Value>, max: usize, what: &str) -> AppResult<String> {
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
    if raw.chars().any(char::is_control) {
        return Err(AppError::bad_request(format!("{what}不能含控制字符。")));
    }
    Ok(raw)
}

fn item_id(entry: &Map<String, Value>) -> Option<&Value> {
    entry.get("itemId").or_else(|| entry.get("id"))
}

fn reject_unknown(entry: &Map<String, Value>, allowed: &[&str], what: &str) -> AppResult<()> {
    for key in entry.keys() {
        ensure(
            allowed.contains(&key.as_str()),
            StatusCode::BAD_REQUEST,
            format!("{what}不支持字段 {key}。"),
        )?;
    }
    Ok(())
}

fn generate_id(used: &HashSet<String>) -> String {
    for index in 1..=100_000 {
        let candidate = format!("I{index}");
        if !used.contains(&candidate) {
            return candidate;
        }
    }
    format!("I{}", used.len() + 1)
}

fn ensure_round_state(item: &mut ChecklistItem, round: i64, now: &str) {
    if item.active && !item.rounds.contains_key(&round) {
        item.rounds.insert(round, RoundRecord::pending(round));
    }
    if item.active && item.rounds.get(&round).is_some_and(|r| r.status.is_empty()) {
        if let Some(record) = item.rounds.get_mut(&round) {
            record.status = "pending".into();
            record.required = true;
            record.round = round;
        }
    }
    item.updated_at = Some(now.to_string());
}

fn snapshot_superseded(
    item: &mut ChecklistItem,
    round: i64,
    reason: &str,
    criterion: &str,
    standard_version: i64,
    now: &str,
) {
    let round_state = item.rounds.get(&round).cloned();
    if let Some(state) = round_state {
        item.superseded.push(json!({
            "reason": reason,
            "round": round,
            "supersededAt": now,
            "criterion": criterion,
            "standardVersion": standard_version,
            "state": state,
        }));
    }
}

#[derive(Clone, Debug)]
struct ParsedItemInput {
    id: Option<String>,
    title: String,
    criterion: String,
    state: Option<bool>,
    reason: Option<String>,
}

fn parse_item_input(entry: &Value, existing: bool) -> AppResult<ParsedItemInput> {
    let object = entry
        .as_object()
        .ok_or_else(|| AppError::bad_request("验收条目必须是对象。"))?;
    reject_unknown(
        object,
        &[
            "id",
            "itemId",
            "title",
            "criterion",
            "acceptance",
            "standard",
            "state",
            "active",
            "reason",
        ],
        "验收条目",
    )?;
    let raw_id = object.get("id").or_else(|| object.get("itemId"));
    let id = match raw_id {
        Some(Value::Null) | None => None,
        Some(_) => Some(id_value(raw_id, "验收条目 ID")?),
    };
    let title = text_value(object.get("title"), MAX_TITLE, "验收条目名称")?;
    let criterion_raw = object
        .get("criterion")
        .or_else(|| object.get("acceptance"))
        .or_else(|| object.get("standard"));
    let criterion = text_value(criterion_raw, MAX_CRITERION, "验收标准")?;
    let state = match object.get("state") {
        None | Some(Value::Null) => match object.get("active") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(value)) => Some(*value),
            Some(_) => return Err(AppError::bad_request("active 必须是布尔值。")),
        },
        Some(Value::String(value)) => match value.trim() {
            "active" | "enabled" | "open" => Some(true),
            "cancelled" | "canceled" | "inactive" => Some(false),
            _ => {
                return Err(AppError::bad_request(
                    "条目 state 仅支持 active 或 cancelled。",
                ))
            }
        },
        Some(_) => return Err(AppError::bad_request("条目 state 必须是字符串。")),
    };
    if !existing && state == Some(false) {
        return Err(AppError::bad_request("新验收条目不能直接标记为取消。"));
    }
    let reason = match object.get("reason") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.chars().count() > 500 {
                return Err(AppError::bad_request("条目说明最多 500 字。"));
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(_) => return Err(AppError::bad_request("条目说明必须是文本。")),
    };
    Ok(ParsedItemInput {
        id,
        title,
        criterion,
        state,
        reason,
    })
}

type ParsedRawChecklist = (Option<Vec<Value>>, Vec<Value>, Vec<Value>, Option<String>);

fn raw_items(raw: &Value, allow_ops: bool) -> AppResult<ParsedRawChecklist> {
    if raw.is_array() {
        return Ok((
            Some(raw.as_array().cloned().unwrap_or_default()),
            Vec::new(),
            Vec::new(),
            None,
        ));
    }
    let object = raw
        .as_object()
        .ok_or_else(|| AppError::bad_request("checklist 必须是对象或条目数组。"))?;
    let allowed: &[&str] = if allow_ops {
        &["items", "cancel", "reopen", "reason"]
    } else {
        &["items"]
    };
    reject_unknown(object, allowed, "checklist")?;
    let items = match object.get("items") {
        None => None,
        Some(Value::Array(items)) => Some(items.clone()),
        Some(_) => return Err(AppError::bad_request("checklist.items 必须是数组。")),
    };
    let id_list = |key: &str| -> AppResult<Vec<Value>> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(items)) => Ok(items.clone()),
            Some(_) => Err(AppError::bad_request(format!(
                "checklist.{key} 必须是数组。"
            ))),
        }
    };
    let reason = match object.get("reason") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Some(_) => return Err(AppError::bad_request("checklist.reason 必须是非空文本。")),
    };
    Ok((items, id_list("cancel")?, id_list("reopen")?, reason))
}

fn parse_id_or_entry(entry: &Value) -> AppResult<(String, Option<String>)> {
    if let Some(id) = entry.as_str() {
        let id = id.trim();
        ensure(
            !id.is_empty() && id.chars().count() <= MAX_ID && !id.chars().any(char::is_control),
            StatusCode::BAD_REQUEST,
            "验收条目 ID 无效。",
        )?;
        return Ok((id.to_string(), None));
    }
    let object = entry
        .as_object()
        .ok_or_else(|| AppError::bad_request("条目引用必须是 ID 或对象。"))?;
    reject_unknown(object, &["itemId", "id", "reason"], "条目引用")?;
    let id = id_value(
        object.get("itemId").or_else(|| object.get("id")),
        "验收条目 ID",
    )?;
    let reason = match object.get("reason") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Some(_) => return Err(AppError::bad_request("条目说明必须是文本。")),
    };
    Ok((id, reason))
}

fn cancel_item(item: &mut ChecklistItem, actor: &Actor, reason: &str, now: &str) -> bool {
    if !item.active {
        return false;
    }
    item.active = false;
    item.cancelled_at = Some(now.to_string());
    item.cancelled_by = Some(actor.name.clone());
    item.cancel_reason = Some(reason.to_string());
    item.updated_at = Some(now.to_string());
    true
}

fn reopen_item(
    item: &mut ChecklistItem,
    actor: &Actor,
    reason: &str,
    round: i64,
    now: &str,
) -> bool {
    if item.active {
        return false;
    }
    item.active = true;
    item.cancelled_at = None;
    item.cancelled_by = None;
    item.cancel_reason = None;
    let old_criterion = item.criterion.clone();
    let old_version = item.standard_version;
    snapshot_superseded(
        item,
        round,
        &format!("重开：{reason}"),
        &old_criterion,
        old_version,
        now,
    );
    item.rounds.insert(round, RoundRecord::pending(round));
    item.updated_at = Some(now.to_string());
    let _ = actor;
    true
}

pub fn parse_create(raw: &Value, now: &str) -> AppResult<ChecklistStore> {
    let (items_raw, cancel, reopen, _) = raw_items(raw, false)?;
    let items_raw = items_raw.ok_or_else(|| AppError::bad_request("请提供 checklist.items。"))?;
    if items_raw.is_empty() {
        return Err(AppError::bad_request("验收清单至少包含一个有效项目。"));
    }
    if !cancel.is_empty() || !reopen.is_empty() {
        return Err(AppError::bad_request("新建验收清单不支持 cancel/reopen。"));
    }
    let mut used = HashSet::new();
    let mut items = Vec::new();
    for entry in &items_raw {
        let parsed = parse_item_input(entry, false)?;
        let id = match parsed.id {
            Some(id) => {
                ensure(
                    used.insert(id.clone()),
                    StatusCode::BAD_REQUEST,
                    "验收条目 ID 不能重复。",
                )?;
                id
            }
            None => {
                let id = generate_id(&used);
                used.insert(id.clone());
                id
            }
        };
        let mut item = ChecklistItem {
            id,
            title: parsed.title,
            criterion: parsed.criterion,
            active: true,
            standard_version: 1,
            standard_changed_at: None,
            standard_changed_by: None,
            standard_change_reason: None,
            cancelled_at: None,
            cancelled_by: None,
            cancel_reason: None,
            created_at: Some(now.to_string()),
            updated_at: Some(now.to_string()),
            rounds: BTreeMap::new(),
            superseded: Vec::new(),
        };
        item.rounds.insert(1, RoundRecord::pending(1));
        items.push(item);
    }
    ensure(
        items.len() <= MAX_ITEMS,
        StatusCode::BAD_REQUEST,
        format!("验收清单最多 {MAX_ITEMS} 项。"),
    )?;
    Ok(ChecklistStore {
        schema: 1,
        revision: 1,
        updated_at: now.to_string(),
        items,
    })
}

pub fn apply_definition(
    _work: &Work,
    task: &Task,
    prior: Option<&ChecklistStore>,
    raw: &Value,
    actor: &Actor,
    now: &str,
) -> AppResult<(ChecklistStore, String)> {
    ensure(
        matches!(actor.role.as_str(), "decision" | "admin"),
        StatusCode::FORBIDDEN,
        "仅管理员或决策席可以修改验收清单。",
    )?;
    ensure(
        !workflow::TERMINAL.contains(&task.status.as_str()),
        StatusCode::CONFLICT,
        "已结束任务不能修改验收清单，历史裁决与证据保持不变。",
    )?;
    if raw.is_null() {
        return Err(AppError::conflict(
            "已启用验收清单不能移除；如需停用条目请取消条目并保留历史。",
        ));
    }
    let (items_raw, cancel_raw, reopen_raw, top_reason) = raw_items(raw, true)?;
    if prior.is_none() && items_raw.is_none() {
        return Err(AppError::bad_request("请提供 checklist.items。"));
    }
    let mut store = prior.cloned().unwrap_or(ChecklistStore {
        schema: 1,
        revision: 0,
        updated_at: now.to_string(),
        items: Vec::new(),
    });
    let existing_by_id: HashMap<String, ChecklistItem> = store
        .items
        .iter()
        .cloned()
        .map(|item| (item.id.clone(), item))
        .collect();
    let mut used: HashSet<String> = existing_by_id.keys().cloned().collect();
    let mut changes: Vec<String> = Vec::new();
    let round = task.round;
    let mut mentioned: HashSet<String> = HashSet::new();

    if let Some(list) = items_raw {
        let mut next_items: Vec<ChecklistItem> = Vec::new();
        for entry in &list {
            let existing_id_hint = entry
                .as_object()
                .and_then(|obj| obj.get("id").or_else(|| obj.get("itemId")))
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| existing_by_id.contains_key(s));
            let parsed = parse_item_input(entry, existing_id_hint.is_some())?;
            let id = match parsed.id {
                Some(id) => id,
                None => {
                    let id = generate_id(&used);
                    used.insert(id.clone());
                    id
                }
            };
            if !mentioned.insert(id.clone()) {
                return Err(AppError::bad_request(format!("验收条目 ID 重复：{id}")));
            }
            let reason = parsed.reason.or_else(|| top_reason.clone());
            if let Some(old) = existing_by_id.get(&id) {
                let mut item = old.clone();
                let criterion_changed = old.criterion.trim() != parsed.criterion.trim();
                item.title = parsed.title.clone();
                item.criterion = parsed.criterion.clone();
                item.updated_at = Some(now.to_string());
                let mut reopened = false;
                let mut cancelled = false;
                if parsed.state == Some(false) {
                    if cancel_item(
                        &mut item,
                        actor,
                        reason.as_deref().unwrap_or("清单编辑取消"),
                        now,
                    ) {
                        cancelled = true;
                        changes.push(format!("取消条目 {id}"));
                    }
                } else if parsed.state == Some(true)
                    && !old.active
                    && reopen_item(
                        &mut item,
                        actor,
                        reason.as_deref().unwrap_or("清单编辑恢复"),
                        round,
                        now,
                    )
                {
                    reopened = true;
                    changes.push(format!("重开条目 {id}（须重新验证）"));
                }
                if criterion_changed {
                    snapshot_superseded(
                        &mut item,
                        round,
                        reason.as_deref().unwrap_or("验收标准变更"),
                        &old.criterion,
                        old.standard_version.max(1),
                        now,
                    );
                    item.standard_version = old.standard_version.max(1) + 1;
                    item.standard_changed_at = Some(now.to_string());
                    item.standard_changed_by = Some(actor.name.clone());
                    item.standard_change_reason = Some(
                        reason
                            .clone()
                            .unwrap_or_else(|| "验收标准发生实质变动".into()),
                    );
                    if item.active {
                        item.rounds.insert(round, RoundRecord::pending(round));
                        changes.push(format!(
                            "条目 {id} 标准变更（v{}，须重新验证）",
                            item.standard_version
                        ));
                    } else {
                        changes.push(format!(
                            "条目 {id} 标准变更（v{}，已取消）",
                            item.standard_version
                        ));
                    }
                } else if !reopened && !cancelled && old.title != parsed.title {
                    changes.push(format!("条目 {id} 名称更新"));
                }
                if item.active && !reopened && !criterion_changed {
                    ensure_round_state(&mut item, round, now);
                }
                next_items.push(item);
            } else {
                if parsed.state == Some(false) {
                    return Err(AppError::bad_request("新验收条目不能标记为取消。"));
                }
                let mut item = ChecklistItem {
                    id: id.clone(),
                    title: parsed.title,
                    criterion: parsed.criterion,
                    active: true,
                    standard_version: 1,
                    standard_changed_at: None,
                    standard_changed_by: None,
                    standard_change_reason: None,
                    cancelled_at: None,
                    cancelled_by: None,
                    cancel_reason: None,
                    created_at: Some(now.to_string()),
                    updated_at: Some(now.to_string()),
                    rounds: BTreeMap::new(),
                    superseded: Vec::new(),
                };
                item.rounds.insert(round, RoundRecord::pending(round));
                changes.push(format!("新增条目 {id}"));
                next_items.push(item);
            }
        }
        // Existing items not in the list are cancelled, never deleted.
        for old in &store.items {
            if !mentioned.contains(&old.id) {
                let mut item = old.clone();
                if cancel_item(&mut item, actor, "从验收清单移除", now) {
                    changes.push(format!("取消条目 {}", item.id));
                }
                next_items.push(item);
            }
        }
        store.items = next_items;
    }

    let apply_explicit = |ids: &[Value],
                          reopen: bool,
                          store: &mut ChecklistStore,
                          changes: &mut Vec<String>,
                          actor: &Actor,
                          top_reason: &Option<String>|
     -> AppResult<()> {
        for raw_id in ids {
            let (id, reason) = parse_id_or_entry(raw_id)?;
            let item = store
                .items
                .iter_mut()
                .find(|item| item.id == id)
                .ok_or_else(|| AppError::bad_request(format!("验收条目不存在：{id}")))?;
            let text = reason.or_else(|| top_reason.clone());
            if reopen {
                if reopen_item(
                    item,
                    actor,
                    text.as_deref().unwrap_or("恢复条目"),
                    round,
                    now,
                ) {
                    changes.push(format!("重开条目 {id}（须重新验证）"));
                }
            } else if cancel_item(item, actor, text.as_deref().unwrap_or("取消条目"), now) {
                changes.push(format!("取消条目 {id}"));
            }
        }
        Ok(())
    };
    apply_explicit(
        &cancel_raw,
        false,
        &mut store,
        &mut changes,
        actor,
        &top_reason,
    )?;
    apply_explicit(
        &reopen_raw,
        true,
        &mut store,
        &mut changes,
        actor,
        &top_reason,
    )?;

    for item in &mut store.items {
        if item.active {
            ensure_round_state(item, round, now);
        }
    }
    let active = store.items.iter().filter(|item| item.active).count();
    ensure(
        active > 0,
        StatusCode::BAD_REQUEST,
        "验收清单至少保留一个有效条目；取消全部条目不会生效。",
    )?;
    ensure(
        store.items.len() <= MAX_ITEMS,
        StatusCode::BAD_REQUEST,
        format!("验收清单最多 {MAX_ITEMS} 项。"),
    )?;
    if prior.is_none() && store.items.is_empty() {
        return Err(AppError::bad_request("验收清单至少包含一个有效项目。"));
    }
    let mut summary = changes.join("；");
    if summary.is_empty() {
        if prior.is_none() {
            summary = format!("验收清单已启用（{} 项）", active);
        } else {
            summary = "验收清单未变化".into();
        }
    } else if prior.is_none() {
        summary = format!("验收清单已启用：{summary}");
    } else {
        summary = format!("验收清单已更新：{summary}");
    }
    if changes.is_empty() && prior.is_some() {
        // No effective change: keep revision/timestamp.
        let unchanged = prior.cloned().unwrap_or(store);
        return Ok((unchanged, String::new()));
    }
    store.schema = 1;
    store.revision = prior.map(|p| p.revision).unwrap_or(0) + 1;
    store.updated_at = now.to_string();
    Ok((store, summary))
}

fn parse_evidence_list(
    raw: Option<&Value>,
    task: &Task,
    files: &[WorkFile],
    prior_events: &[Event],
    report_event_id: &str,
    allow_self_report: bool,
) -> AppResult<Vec<EvidenceRecord>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let entries = raw
        .as_array()
        .ok_or_else(|| AppError::bad_request("evidence 必须是数组。"))?;
    ensure(
        entries.len() <= MAX_EVIDENCE,
        StatusCode::BAD_REQUEST,
        format!("每个条目最多引用 {MAX_EVIDENCE} 项证据。"),
    )?;
    let mut result = Vec::new();
    for entry in entries {
        let object = entry
            .as_object()
            .ok_or_else(|| AppError::bad_request("证据引用必须是对象。"))?;
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let note = match object.get("note") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.trim().is_empty() => {
                Some(text.trim().chars().take(500).collect::<String>())
            }
            Some(_) => return Err(AppError::bad_request("证据说明必须是文本。")),
        };
        match kind {
            "file" => {
                reject_unknown(object, &["type", "name", "sha256", "note"], "文件证据")?;
                let name = text_value(object.get("name"), 500, "证据文件名")?;
                let sha = text_value(object.get("sha256"), 64, "证据文件 SHA-256")?.to_lowercase();
                ensure(
                    sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit()),
                    StatusCode::BAD_REQUEST,
                    "证据文件 SHA-256 格式无效。",
                )?;
                let file = files.iter().find(|file| file.name == name).ok_or_else(|| {
                    AppError::bad_request(format!("证据文件不存在于当前 Work：{name}"))
                })?;
                ensure(
                    file.task_id.as_deref() == Some(task.id.as_str()),
                    StatusCode::BAD_REQUEST,
                    format!("只能引用当前任务的专属文件：{name}"),
                )?;
                ensure(
                    file.sha256.eq_ignore_ascii_case(&sha),
                    StatusCode::BAD_REQUEST,
                    format!("证据文件校验值与当前文件不一致，请引用准确版本：{name}"),
                )?;
                result.push(EvidenceRecord {
                    kind: "file".into(),
                    name: Some(file.name.clone()),
                    sha256: Some(file.sha256.clone()),
                    bytes: Some(file.bytes),
                    task_id: file.task_id.clone(),
                    uploaded_at: Some(file.uploaded_at.clone()),
                    event_id: None,
                    event_type: None,
                    event_round: None,
                    event_seat: None,
                    note,
                    self_report: None,
                    source_name: file.source_name.clone(),
                });
            }
            "event" | "report" => {
                reject_unknown(object, &["type", "eventId", "note"], "事件证据")?;
                let event_id = object
                    .get("eventId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if event_id.is_empty() && kind == "report" && allow_self_report {
                    result.push(EvidenceRecord {
                        kind: "report".into(),
                        name: None,
                        sha256: None,
                        bytes: None,
                        task_id: None,
                        uploaded_at: None,
                        event_id: Some(report_event_id.to_string()),
                        event_type: Some("report".into()),
                        event_round: Some(task.round),
                        event_seat: Some(task.owner.clone()),
                        note,
                        self_report: Some(true),
                        source_name: None,
                    });
                    continue;
                }
                ensure(
                    !event_id.is_empty(),
                    StatusCode::BAD_REQUEST,
                    "事件证据必须提供 eventId。",
                )?;
                let event = prior_events
                    .iter()
                    .find(|event| event.id == event_id)
                    .ok_or_else(|| {
                        AppError::bad_request(format!("引用的任务事件不存在：{event_id}"))
                    })?;
                ensure(
                    event.round == task.round,
                    StatusCode::BAD_REQUEST,
                    "只能引用当前轮次的有效事件。",
                )?;
                if kind == "report" {
                    ensure(
                        event.kind == "report",
                        StatusCode::BAD_REQUEST,
                        "report 类型证据必须引用当前任务的报告事件。",
                    )?;
                }
                result.push(EvidenceRecord {
                    kind: kind.into(),
                    name: None,
                    sha256: None,
                    bytes: None,
                    task_id: Some(task.id.clone()),
                    uploaded_at: None,
                    event_id: Some(event.id.clone()),
                    event_type: Some(event.kind.clone()),
                    event_round: Some(event.round),
                    event_seat: Some(event.seat_id.clone()),
                    note,
                    self_report: None,
                    source_name: None,
                });
            }
            _ => {
                return Err(AppError::bad_request(
                    "证据类型仅支持 file、event 或 report。",
                ));
            }
        }
    }
    Ok(result)
}

fn validate_stored_evidence(
    evidence: &EvidenceRecord,
    task: &Task,
    events: &[Event],
    files: &[WorkFile],
) -> AppResult<()> {
    match evidence.kind.as_str() {
        "file" => {
            let name = evidence.name.as_deref().unwrap_or("");
            let sha = evidence.sha256.as_deref().unwrap_or("").to_lowercase();
            let file = files.iter().find(|file| file.name == name);
            let valid = file.is_some_and(|file| {
                file.task_id.as_deref() == Some(task.id.as_str())
                    && file.sha256.eq_ignore_ascii_case(&sha)
            });
            ensure(
                valid,
                StatusCode::CONFLICT,
                "条目证据文件缺失或已换版，不能冒充通过；请在本轮重新提交回应与有效证据。",
            )?;
        }
        "event" | "report" => {
            let event_id = evidence.event_id.as_deref().unwrap_or("");
            let event = events.iter().find(|event| event.id == event_id);
            let valid = event.is_some_and(|event| {
                event.round == task.round && (evidence.kind != "report" || event.kind == "report")
            });
            ensure(
                valid,
                StatusCode::CONFLICT,
                "条目证据事件缺失或不是本轮有效事件，不能冒充通过。",
            )?;
        }
        _ => {
            return Err(AppError::conflict("存在无法识别的条目证据，不能通过。"));
        }
    }
    Ok(())
}

fn current_item<'a>(store: &'a mut ChecklistStore, id: &str) -> AppResult<&'a mut ChecklistItem> {
    store
        .items
        .iter_mut()
        .find(|item| item.id == id)
        .ok_or_else(|| AppError::bad_request(format!("验收条目不存在：{id}")))
}

fn check_unique_items<'a>(
    entries: &'a [Value],
    what: &str,
) -> AppResult<Vec<&'a Map<String, Value>>> {
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(entries.len());
    for entry in entries {
        let object = entry
            .as_object()
            .ok_or_else(|| AppError::bad_request(format!("{what}必须是对象。")))?;
        let id = id_value(item_id(object), "验收条目 ID")?;
        ensure(
            seen.insert(id.clone()),
            StatusCode::BAD_REQUEST,
            format!("{what}中的条目不能重复：{id}"),
        )?;
        result.push(object);
    }
    Ok(result)
}

fn parse_reason_or_comment(object: &Map<String, Value>, max: usize) -> AppResult<String> {
    match object
        .get("reason")
        .or_else(|| object.get("comment"))
        .or_else(|| object.get("text"))
    {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.chars().count() > max {
                return Err(AppError::bad_request(format!("说明最多 {max} 字。")));
            }
            Ok(trimmed.to_string())
        }
        Some(_) => Err(AppError::bad_request("说明必须是文本。")),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn apply_flow(
    work: &Work,
    task_before: &Task,
    task_after: &Task,
    prior_events: &[Event],
    events: &mut [Event],
    prior_len: usize,
    prior: Option<&ChecklistStore>,
    actor: &Actor,
    body: &Map<String, Value>,
    files: &[WorkFile],
    now: &str,
) -> AppResult<Option<ChecklistStore>> {
    if work.is_long_task() {
        return Ok(None);
    }
    let Some(append_value) = body.get("append") else {
        return Ok(None);
    };
    let Some(append) = append_value.as_object() else {
        return Ok(None);
    };
    let kind = append.get("type").and_then(Value::as_str).unwrap_or("");
    if !matches!(kind, "report" | "review" | "decision") {
        if let Some(store) = prior {
            ensure(
                !append.contains_key("items"),
                StatusCode::BAD_REQUEST,
                "只有 report、review 或 decision 可以携带 items。",
            )?;
            let _ = store;
        } else if append.contains_key("items") {
            return Err(AppError::bad_request(
                "该任务未启用验收清单，不能提交逐项条目。",
            ));
        }
        return Ok(None);
    }
    let has_items = append.contains_key("items");
    if prior.is_none() {
        if has_items {
            return Err(AppError::bad_request(
                "该任务未启用验收清单，不能提交逐项条目。",
            ));
        }
        return Ok(None);
    }
    let mut store = prior.cloned().unwrap_or_default();
    let round = task_before.round;
    let round_value = body.get("round").and_then(Value::as_i64);
    let round_ok = round_value == Some(round);
    ensure(
        round_ok,
        if round_value.is_none() {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::CONFLICT
        },
        "启用验收清单的任务提交报告、评审或裁决须携带当前轮次 round，且不得重放旧轮次。",
    )?;
    let event_index = events
        .iter()
        .enumerate()
        .skip(prior_len)
        .rev()
        .find(|(_, event)| event.kind == kind)
        .map(|(index, _)| index)
        .ok_or_else(|| AppError::internal("未找到本次提交对应的协作记录。"))?;
    let event_id = events[event_index].id.clone();
    let event_at = events[event_index].created_at.clone();
    let event_verdict = events[event_index].verdict.clone();
    let event_text = events[event_index].text.clone();

    match kind {
        "report" => {
            if !has_items {
                return Ok(None);
            }
            let entries = append
                .get("items")
                .and_then(Value::as_array)
                .ok_or_else(|| AppError::bad_request("items 必须是数组。"))?;
            ensure(
                !entries.is_empty(),
                StatusCode::BAD_REQUEST,
                "report 的 items 不能为空。",
            )?;
            let objects = check_unique_items(entries, "报告条目")?;
            // Validate everything before mutating the cloned store.
            let mut updates: Vec<(String, ResponseRecord, String)> = Vec::new();
            for object in objects {
                reject_unknown(
                    object,
                    &["itemId", "id", "response", "text", "evidence"],
                    "报告条目",
                )?;
                let id = id_value(item_id(object), "验收条目 ID")?;
                let item = current_item(&mut store, &id)?;
                ensure(
                    item.active,
                    StatusCode::BAD_REQUEST,
                    format!("验收条目已取消：{id}"),
                )?;
                let current_round = item
                    .rounds
                    .get(&round)
                    .cloned()
                    .unwrap_or_else(|| RoundRecord::pending(round));
                ensure(
                    !(current_round.carried && current_round.status == "passed"),
                    StatusCode::CONFLICT,
                    format!(
                        "验收条目 {id} 已沿用上轮通过，无需本轮重报，原证据与裁决来源保持不变。"
                    ),
                )?;
                let response_raw = object.get("response").or_else(|| object.get("text"));
                let response_text = text_value(response_raw, MAX_RESPONSE, "条目回应")?;
                let evidence = parse_evidence_list(
                    object.get("evidence"),
                    task_before,
                    files,
                    prior_events,
                    &event_id,
                    true,
                )?;
                let status = if evidence.is_empty() {
                    "needs_evidence".to_string()
                } else {
                    "responded".to_string()
                };
                let record = ResponseRecord {
                    text: response_text,
                    evidence,
                    event_id: event_id.clone(),
                    round,
                    seat_id: actor.seat_id.clone(),
                    author: actor.name.clone(),
                    at: event_at.clone(),
                };
                updates.push((id, record, status));
            }
            let mut meta_items = Vec::new();
            for (id, record, status) in updates {
                let item = current_item(&mut store, &id)?;
                let round_record = item
                    .rounds
                    .entry(round)
                    .or_insert_with(|| RoundRecord::pending(round));
                round_record.round = round;
                round_record.status = status.clone();
                round_record.required = true;
                round_record.carried = false;
                round_record.carried_from_round = None;
                round_record.response = Some(record.clone());
                round_record.review_comments.clear();
                round_record.decision = None;
                item.updated_at = Some(now.to_string());
                meta_items.push(json!({
                    "itemId": id,
                    "status": status,
                    "response": record.text,
                    "evidence": record.evidence,
                }));
            }
            events[event_index].meta = Some(json!({
                "checklist": {"kind":"report","round":round,"items":meta_items}
            }));
            store.revision = (prior.map(|p| p.revision).unwrap_or(0)) + 1;
            store.updated_at = now.to_string();
            Ok(Some(store))
        }
        "review" => {
            if !has_items {
                return Ok(None);
            }
            let entries = append
                .get("items")
                .and_then(Value::as_array)
                .ok_or_else(|| AppError::bad_request("items 必须是数组。"))?;
            ensure(
                !entries.is_empty(),
                StatusCode::BAD_REQUEST,
                "review 的 items 不能为空。",
            )?;
            let objects = check_unique_items(entries, "评审条目")?;
            let mut comments: Vec<(String, String)> = Vec::new();
            for object in objects {
                reject_unknown(object, &["itemId", "id", "comment", "text"], "评审条目")?;
                let id = id_value(item_id(object), "验收条目 ID")?;
                let item = current_item(&mut store, &id)?;
                ensure(
                    item.active,
                    StatusCode::BAD_REQUEST,
                    format!("验收条目已取消：{id}"),
                )?;
                let comment = text_value(
                    object.get("comment").or_else(|| object.get("text")),
                    4000,
                    "评审意见",
                )?;
                comments.push((id, comment));
            }
            let mut meta_items = Vec::new();
            for (id, comment) in comments {
                let item = current_item(&mut store, &id)?;
                let round_record = item
                    .rounds
                    .entry(round)
                    .or_insert_with(|| RoundRecord::pending(round));
                round_record.review_comments.push(ReviewComment {
                    event_id: event_id.clone(),
                    seat_id: actor.seat_id.clone(),
                    author: actor.name.clone(),
                    at: event_at.clone(),
                    verdict: event_verdict.clone(),
                    comment: comment.clone(),
                });
                item.updated_at = Some(now.to_string());
                meta_items.push(json!({"itemId": id, "comment": comment}));
            }
            events[event_index].meta = Some(json!({
                "checklist": {"kind":"review","round":round,"items":meta_items}
            }));
            store.revision = (prior.map(|p| p.revision).unwrap_or(0)) + 1;
            store.updated_at = now.to_string();
            Ok(Some(store))
        }
        "decision" => {
            let entries = append
                .get("items")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    AppError::bad_request("启用验收清单的裁决须提交 items 逐项结论。")
                })?;
            ensure(
                !entries.is_empty(),
                StatusCode::BAD_REQUEST,
                "启用验收清单的裁决须提交 items 逐项结论。",
            )?;
            let objects = check_unique_items(entries, "裁决条目")?;
            let overall = event_verdict.as_deref().unwrap_or("");
            ensure(
                matches!(overall, "accept" | "revise" | "reject"),
                StatusCode::BAD_REQUEST,
                "裁决结论无效。",
            )?;
            let decision_seats: Vec<_> = work
                .seats
                .iter()
                .filter(|seat| seat.role == "decision")
                .collect();
            ensure(
                actor.role == "decision"
                    && decision_seats.len() == 1
                    && actor.seat_id == decision_seats[0].id,
                StatusCode::FORBIDDEN,
                "只有本 Work 唯一决策席可以作出逐项结论与整单裁决。",
            )?;
            let mut parsed: Vec<(String, String, String)> = Vec::new();
            for object in objects {
                reject_unknown(
                    object,
                    &["itemId", "id", "verdict", "reason", "comment"],
                    "裁决条目",
                )?;
                let id = id_value(item_id(object), "验收条目 ID")?;
                let verdict = object
                    .get("verdict")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                ensure(
                    matches!(verdict, "pass" | "revise" | "fail"),
                    StatusCode::BAD_REQUEST,
                    format!("条目 {id} 的 verdict 须为 pass、revise 或 fail。"),
                )?;
                let reason = parse_reason_or_comment(object, 2000)?;
                let item = store
                    .items
                    .iter()
                    .find(|item| item.id == id)
                    .ok_or_else(|| AppError::bad_request(format!("验收条目不存在：{id}")))?;
                ensure(
                    item.active,
                    StatusCode::BAD_REQUEST,
                    format!("验收条目已取消：{id}"),
                )?;
                parsed.push((id, verdict.to_string(), reason));
            }
            let active: Vec<ChecklistItem> = store
                .items
                .iter()
                .filter(|item| item.active)
                .cloned()
                .collect();
            let decision_map: HashMap<String, (String, String)> = parsed
                .iter()
                .map(|(id, verdict, reason)| (id.clone(), (verdict.clone(), reason.clone())))
                .collect();
            for item in &active {
                let current = item
                    .rounds
                    .get(&round)
                    .cloned()
                    .unwrap_or_else(|| RoundRecord::pending(round));
                let carried_passed = current.carried && current.status == "passed";
                if !carried_passed && !decision_map.contains_key(&item.id) {
                    return Err(AppError::bad_request(format!(
                        "裁决须为未沿用条目 {} 给出逐项结论。",
                        item.id
                    )));
                }
            }
            let mut effective_revise = 0usize;
            for item in &active {
                let current = item
                    .rounds
                    .get(&round)
                    .cloned()
                    .unwrap_or_else(|| RoundRecord::pending(round));
                let carried_passed = current.carried && current.status == "passed";
                if let Some((verdict, _)) = decision_map.get(&item.id) {
                    if carried_passed {
                        match overall {
                            "accept" => {
                                ensure(
                                    verdict == "pass",
                                    StatusCode::BAD_REQUEST,
                                    format!("已沿用通过条目 {} 在整单通过时只能为 pass。", item.id),
                                )?;
                            }
                            "revise" => match verdict.as_str() {
                                "pass" => {}
                                "revise" => effective_revise += 1,
                                _ => {
                                    return Err(AppError::bad_request(format!(
                                        "已沿用通过条目 {} 在退回修改时只能为 pass 或 revise。",
                                        item.id
                                    )));
                                }
                            },
                            "reject" => match verdict.as_str() {
                                "pass" => {}
                                "fail" => {}
                                "revise" => effective_revise += 1,
                                _ => unreachable!(),
                            },
                            _ => {}
                        }
                        continue;
                    }
                    match overall {
                        "accept" => {
                            ensure(
                                verdict == "pass",
                                StatusCode::BAD_REQUEST,
                                format!("整单验收通过时条目 {} 必须为 pass。", item.id),
                            )?;
                        }
                        "revise" => {
                            ensure(
                                matches!(verdict.as_str(), "pass" | "revise"),
                                StatusCode::BAD_REQUEST,
                                format!("整单退回修改时条目 {} 只能为 pass 或 revise。", item.id),
                            )?;
                            if verdict == "revise" {
                                effective_revise += 1;
                            }
                        }
                        "reject" => {}
                        _ => {}
                    }
                }
            }
            if overall == "revise" && effective_revise == 0 {
                return Err(AppError::bad_request(
                    "退回修改须至少指定一个需重做的条目。",
                ));
            }
            let mut meta_items = Vec::new();
            for item in &active {
                let Some((verdict, reason)) = decision_map.get(&item.id) else {
                    continue;
                };
                let item_ref = current_item(&mut store, &item.id)?;
                let current = item_ref
                    .rounds
                    .get(&round)
                    .cloned()
                    .unwrap_or_else(|| RoundRecord::pending(round));
                let carried_passed = current.carried && current.status == "passed";
                if carried_passed && verdict == "pass" {
                    meta_items.push(json!({
                        "itemId": item.id, "verdict": "pass", "reason": reason,
                        "carriedFromRound": current.carried_from_round,
                        "decisionSourceRound": current.carried_from_round,
                    }));
                    continue;
                }
                if verdict == "pass" {
                    let response = current.response.as_ref().ok_or_else(|| {
                        AppError::conflict(format!(
                            "条目 {} 缺少本轮有效回应，不能冒充通过。",
                            item.id
                        ))
                    })?;
                    ensure(
                        !response.text.trim().is_empty() && !response.evidence.is_empty(),
                        StatusCode::CONFLICT,
                        format!("条目 {} 缺少本轮有效证据，不能冒充通过。", item.id),
                    )?;
                    for evidence in &response.evidence {
                        validate_stored_evidence(evidence, task_before, prior_events, files)?;
                    }
                }
                if verdict == "fail" && overall != "reject" {
                    return Err(AppError::bad_request("只有整单拒绝时才能给出 fail。"));
                }
                let round_record = item_ref
                    .rounds
                    .entry(round)
                    .or_insert_with(|| RoundRecord::pending(round));
                round_record.round = round;
                round_record.carried = false;
                round_record.carried_from_round = None;
                round_record.required = true;
                round_record.status = match verdict.as_str() {
                    "pass" => "passed",
                    "revise" => "revise",
                    _ => "failed",
                }
                .into();
                round_record.decision = Some(DecisionRecord {
                    verdict: verdict.clone(),
                    reason: reason.clone(),
                    event_id: event_id.clone(),
                    seat_id: actor.seat_id.clone(),
                    author: actor.name.clone(),
                    at: event_at.clone(),
                    round,
                    standard_version: item.standard_version.max(1),
                    criterion: item.criterion.clone(),
                });
                item_ref.updated_at = Some(now.to_string());
                meta_items.push(json!({
                    "itemId": item.id, "verdict": verdict, "reason": reason,
                    "decisionSourceRound": round,
                }));
            }
            // For revise, create the next round's stable item records:
            // passed items carry their original evidence/decision source, revised items require recheck.
            if overall == "revise" {
                let next_round = task_after.round;
                let active_ids: Vec<String> = store
                    .items
                    .iter()
                    .filter(|item| item.active)
                    .map(|item| item.id.clone())
                    .collect();
                for id in active_ids {
                    let item_ref = current_item(&mut store, &id)?;
                    let current = item_ref
                        .rounds
                        .get(&round)
                        .cloned()
                        .unwrap_or_else(|| RoundRecord::pending(round));
                    let source_round = if current.status == "passed" {
                        if current.carried {
                            current.carried_from_round.unwrap_or(round)
                        } else {
                            round
                        }
                    } else {
                        round
                    };
                    if current.status == "passed" {
                        item_ref
                            .rounds
                            .insert(next_round, RoundRecord::carried(next_round, source_round));
                    } else {
                        item_ref
                            .rounds
                            .insert(next_round, RoundRecord::pending(next_round));
                    }
                    item_ref.updated_at = Some(now.to_string());
                }
            }
            events[event_index].meta = Some(json!({
                "checklist": {
                    "kind":"decision",
                    "round":round,
                    "verdict":overall,
                    "text":event_text,
                    "items":meta_items,
                }
            }));
            store.revision = (prior.map(|p| p.revision).unwrap_or(0)) + 1;
            store.updated_at = now.to_string();
            Ok(Some(store))
        }
        _ => Ok(None),
    }
}

fn evidence_view(
    evidence: &EvidenceRecord,
    task: &Task,
    files: &[WorkFile],
    events: &[Event],
) -> Value {
    let mut value = serde_json::to_value(evidence).unwrap_or(Value::Null);
    if let Some(object) = value.as_object_mut() {
        object.insert("type".into(), Value::String(evidence.kind.clone()));
        let mut source_name = evidence.source_name.clone();
        let available;
        let missing;
        match evidence.kind.as_str() {
            "file" => {
                let name = evidence.name.as_deref().unwrap_or("");
                let sha = evidence.sha256.as_deref().unwrap_or("").to_lowercase();
                let matched = files.iter().find(|file| {
                    file.name == name
                        && file.task_id.as_deref() == Some(task.id.as_str())
                        && file.sha256.eq_ignore_ascii_case(&sha)
                });
                available = matched.is_some();
                if source_name.is_none() {
                    source_name = matched.and_then(|file| file.source_name.clone());
                }
                missing = !available;
            }
            "event" | "report" => {
                let event_id = evidence.event_id.as_deref().unwrap_or("");
                available = events
                    .iter()
                    .any(|event| event.id == event_id && event.round == task.round);
                missing = !available;
            }
            _ => {
                available = false;
                missing = true;
            }
        }
        object.insert("available".into(), Value::Bool(available));
        object.insert("missing".into(), Value::Bool(missing));
        let server_name = evidence.name.clone();
        let server_renamed = source_name
            .as_deref()
            .zip(server_name.as_deref())
            .is_some_and(|(source, server)| source != server);
        object.insert(
            "sourceName".into(),
            source_name.map(Value::String).unwrap_or(Value::Null),
        );
        object.insert("serverRenamed".into(), Value::Bool(server_renamed));
    }
    value
}

fn response_view(
    response: &ResponseRecord,
    task: &Task,
    files: &[WorkFile],
    events: &[Event],
) -> Value {
    json!({
        "text": response.text,
        "eventId": response.event_id,
        "round": response.round,
        "seatId": response.seat_id,
        "author": response.author,
        "at": response.at,
        "evidence": response.evidence.iter().map(|ev| evidence_view(ev, task, files, events)).collect::<Vec<_>>(),
    })
}

fn round_view(
    record: &Option<RoundRecord>,
    round: i64,
    task: &Task,
    files: &[WorkFile],
    events: &[Event],
) -> Value {
    let Some(record) = record else {
        return json!({
            "round": round, "status": "pending", "required": true, "carried": false,
            "carriedFromRound": null, "response": null, "reviewComments": [], "decision": null,
        });
    };
    json!({
        "round": record.round,
        "status": record.status,
        "required": record.required,
        "carried": record.carried,
        "carriedFromRound": record.carried_from_round,
        "response": record.response.as_ref().map(|r| response_view(r, task, files, events)),
        "reviewComments": record.review_comments,
        "decision": record.decision,
    })
}

pub fn view(store: &ChecklistStore, task: &Task, files: &[WorkFile], events: &[Event]) -> Value {
    let mut active_count = 0usize;
    let mut completed = 0usize;
    let mut responded = 0usize;
    let mut needs_evidence = 0usize;
    let mut cancelled = 0usize;
    let mut items_view = Vec::new();
    for item in &store.items {
        if !item.active {
            cancelled += 1;
        } else {
            active_count += 1;
        }
        let current = item
            .rounds
            .get(&task.round)
            .cloned()
            .unwrap_or_else(|| RoundRecord::pending(task.round));
        let mut status = current.status.clone();
        if status.is_empty() {
            status = "pending".into();
        }
        let mut required = current.required;
        let mut carried = current.carried;
        let mut carried_from = current.carried_from_round;
        let mut effective_response = current.response.clone();
        let mut effective_comments = current.review_comments.clone();
        let mut effective_decision = current.decision.clone();
        let mut decision_round = current.decision.as_ref().map(|d| d.round);
        if !item.active {
            status = "cancelled".into();
            required = false;
            carried = false;
            carried_from = None;
        } else if current.carried && current.status == "passed" {
            let source_round = current.carried_from_round.unwrap_or(task.round);
            if let Some(source) = item.rounds.get(&source_round) {
                effective_response = source.response.clone();
                effective_comments = source.review_comments.clone();
                effective_decision = source.decision.clone();
                decision_round = source
                    .decision
                    .as_ref()
                    .map(|d| d.round)
                    .or(Some(source_round));
            }
            status = "passed".into();
            required = false;
            carried = true;
            carried_from = Some(source_round);
        }
        if item.active {
            match status.as_str() {
                "passed" => completed += 1,
                "responded" => responded += 1,
                "needs_evidence" => needs_evidence += 1,
                _ => {}
            }
        }
        let history: Vec<Value> = item
            .rounds
            .iter()
            .map(|(round, record)| round_view(&Some(record.clone()), *round, task, files, events))
            .collect();
        items_view.push(json!({
            "id": item.id,
            "title": item.title,
            "criterion": item.criterion,
            "acceptance": item.criterion,
            "active": item.active,
            "state": if item.active { "active" } else { "cancelled" },
            "standardVersion": item.standard_version.max(1),
            "standardChangedAt": item.standard_changed_at,
            "standardChangedBy": item.standard_changed_by,
            "standardChangeReason": item.standard_change_reason,
            "cancelledAt": item.cancelled_at,
            "cancelledBy": item.cancelled_by,
            "cancelReason": item.cancel_reason,
            "createdAt": item.created_at,
            "updatedAt": item.updated_at,
            "status": status,
            "required": item.active && required,
            "carried": item.active && carried,
            "carriedFromRound": if item.active { carried_from.map(Value::from).unwrap_or(Value::Null) } else { Value::Null },
            "response": effective_response.as_ref().map(|r| response_view(r, task, files, events)),
            "evidence": effective_response.as_ref().map(|r| r.evidence.iter().map(|ev| evidence_view(ev, task, files, events)).collect::<Vec<_>>()).unwrap_or_default(),
            "reviewComments": effective_comments,
            "decision": effective_decision,
            "decisionRound": decision_round,
            "decisionSourceRound": decision_round,
            "history": history,
            "standardHistory": item.superseded,
        }));
    }
    let total = active_count;
    let remaining = total.saturating_sub(completed);
    json!({
        "enabled": true,
        "schema": store.schema.max(1),
        "revision": store.revision,
        "updatedAt": store.updated_at,
        "round": task.round,
        "total": total,
        "activeCount": total,
        "cancelledCount": cancelled,
        "completed": completed,
        "remaining": remaining,
        "responded": responded,
        "needsEvidence": needs_evidence,
        "items": items_view,
    })
}

pub async fn attach(
    state: &AppState,
    work: &Work,
    task: &Task,
    events: &[Event],
    view: &mut Value,
) -> AppResult<()> {
    if work.is_long_task() {
        return Ok(());
    }
    if let Some(store) = load(&state.db, &task.id).await? {
        let files = load_files(&state.db, &work.id).await?;
        if let Some(object) = view.as_object_mut() {
            object.insert("checklist".into(), self::view(&store, task, &files, events));
        }
    }
    Ok(())
}

pub async fn prompt_section(
    state: &AppState,
    work: &Work,
    task: &Task,
    events: &[Event],
) -> AppResult<String> {
    if work.is_long_task() {
        return Ok(String::new());
    }
    let Some(store) = load(&state.db, &task.id).await? else {
        return Ok(String::new());
    };
    let files = load_files(&state.db, &work.id).await?;
    let checklist = view(&store, task, &files, events);
    let mut lines = vec![
        String::new(),
        "## 验收清单".into(),
        String::new(),
        format!(
            "项目 {} 项，当前已通过 {} 项，剩余 {} 项；本项目清单只做逐项记录，不替代决策席裁决。",
            checklist["total"], checklist["completed"], checklist["remaining"]
        ),
    ];
    for item in checklist["items"].as_array().into_iter().flatten() {
        let status = item["status"].as_str().unwrap_or("");
        let carried = if item["carried"] == true {
            format!(
                "（沿用第 {} 轮）",
                item["carriedFromRound"].as_i64().unwrap_or(task.round)
            )
        } else {
            String::new()
        };
        lines.push(format!(
            "- {} {} · {} · 标准 v{} · 状态 {}{}",
            item["id"].as_str().unwrap_or(""),
            item["title"].as_str().unwrap_or(""),
            item["criterion"].as_str().unwrap_or(""),
            item["standardVersion"].as_i64().unwrap_or(1),
            status,
            carried,
        ));
        if let Some(decision) = item.get("decision").filter(|v| v.is_object()) {
            lines.push(format!(
                "  - 裁决 {}（第 {} 轮）{}",
                decision["verdict"].as_str().unwrap_or(""),
                decision["round"].as_i64().unwrap_or(task.round),
                decision["reason"].as_str().unwrap_or(""),
            ));
        }
        if let Some(response) = item.get("response").filter(|v| v.is_object()) {
            lines.push(format!(
                "  - 回应：{}",
                response["text"].as_str().unwrap_or("")
            ));
            for evidence in response["evidence"].as_array().into_iter().flatten() {
                let kind = evidence["type"].as_str().unwrap_or("");
                if kind == "file" {
                    lines.push(format!(
                        "  - 证据文件：{} SHA-256 {}（{}）",
                        evidence["name"].as_str().unwrap_or(""),
                        evidence["sha256"].as_str().unwrap_or(""),
                        if evidence["available"] == true {
                            "可核验"
                        } else {
                            "缺失/已变更"
                        },
                    ));
                } else {
                    lines.push(format!(
                        "  - 证据事件：{} {} 第 {} 轮",
                        evidence["eventId"].as_str().unwrap_or(""),
                        evidence["eventType"].as_str().unwrap_or(""),
                        evidence["eventRound"].as_i64().unwrap_or(0),
                    ));
                }
            }
        }
        if let Some(comments) = item["reviewComments"].as_array().filter(|a| !a.is_empty()) {
            for comment in comments {
                lines.push(format!(
                    "  - 评审 {}：{}",
                    comment["author"].as_str().unwrap_or(""),
                    comment["comment"].as_str().unwrap_or("")
                ));
            }
        }
    }
    lines.push(String::new());
    lines.push("逐项回应/证据格式：append.items=[{\"itemId\":\"...\",\"response\":\"...\",\"evidence\":[{\"type\":\"file\",\"name\":\"...\",\"sha256\":\"...\"}|{\"type\":\"event\",\"eventId\":\"...\"}|{\"type\":\"report\"}]}]；裁决 append.items=[{\"itemId\":\"...\",\"verdict\":\"pass|revise|fail\",\"reason\":\"...\"}]。只引用当前任务本轮有效证据；无清单任务不适用。".into());
    Ok(format!("{}\n", lines.join("\n")))
}
