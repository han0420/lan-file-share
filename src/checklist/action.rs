use super::*;
use crate::workflow::{fields, label_value};
use serde_json::Map;
use sqlx::{Sqlite, Transaction};

type Body = Map<String, Value>;

fn conflict(message: &str) -> AppError {
    AppError::conflict(format!(
        "{message} 请重新读取 GET /api/agent/next，按最新模板继续。"
    ))
}

fn text(body: &Body, key: &str, max: usize) -> AppResult<String> {
    let value = body.get(key).and_then(Value::as_str).unwrap_or("").trim();
    if value.is_empty() || value.chars().count() > max || value.contains('\0') {
        return Err(AppError::bad_request(format!(
            "请填写 {key}，最多 {max} 字。"
        )));
    }
    Ok(value.into())
}

fn validate_fields(body: &Body, action: &str) -> AppResult<()> {
    let mut keys = vec!["action", "version", "requestId", "assignmentId"];
    let extra: &[&str] = match action {
        "take" => &["note", "verify"],
        "create_plan" => &["items"],
        "save_progress" | "block" | "finish_item_and_handoff" => {
            &["itemId", "result", "next", "evidence", "workspace", "files"]
        }
        "handoff" => &[
            "itemId",
            "result",
            "next",
            "evidence",
            "workspace",
            "files",
            "note",
        ],
        "finish_item" => &["itemId", "result", "evidence", "workspace", "files"],
        "finish" => &["report"],
        "set_coordinator" => &["toSeat"],
        "assign" => &["itemId", "toSeat", "instruction"],
        "reopen_item" => &["itemId", "reason"],
        "add_item" => &["title", "acceptance", "reason"],
        "edit_item" => &["itemId", "title", "acceptance", "reason"],
        "move_item" => &["itemId", "beforeId", "reason"],
        _ => {
            return Err(AppError::bad_request(
                "未知 action，请读取 GET /api/agent/next。",
            ))
        }
    };
    keys.extend_from_slice(extra);
    fields(body, &keys)
}

fn new_item(n: usize, body: &Body) -> AppResult<Item> {
    let title = label_value(body.get("title"), 200, "清单项标题 title")?;
    let acceptance = text(body, "acceptance", 1000)?;
    Ok(Item {
        id: format!("T{n:02}"),
        title,
        acceptance,
        status: "todo".into(),
        ..Default::default()
    })
}

fn item_index(board: &Board, body: &Body) -> AppResult<usize> {
    let id = text(body, "itemId", 12)?;
    board
        .items
        .iter()
        .position(|i| i.id == id)
        .ok_or_else(|| conflict("清单项不存在。"))
}

fn target<'a>(work: &'a Work, body: &Body) -> AppResult<Option<&'a crate::model::Member>> {
    let seat = body
        .get("toSeat")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::bad_request("请填写 toSeat，清空时传空字符串。"))?;
    if seat.is_empty() {
        return Ok(None);
    }
    work.seats
        .iter()
        .find(|s| s.id == seat && s.role == "worker")
        .and_then(|s| s.member.as_ref())
        .map(Some)
        .ok_or_else(|| AppError::bad_request("请指定本任务中已接入的执行席。"))
}

async fn verify_file(
    state: &AppState,
    files: &[WorkFile],
    name: &str,
    hash: Option<&str>,
) -> AppResult<FileRef> {
    let missing = || {
        conflict(&format!(
            "文件 {name} 尚未上传、已移除或版本不符，请先核对工作副本。"
        ))
    };
    let file = files
        .iter()
        .find(|f| f.name == name && hash.is_none_or(|sha| sha == f.sha256))
        .ok_or_else(missing)?;
    let path = state
        .cfg
        .blobs_dir
        .join(&file.sha256[..2])
        .join(&file.sha256);
    let info = tokio::fs::metadata(path).await.map_err(|_| missing())?;
    if !info.is_file() || info.len() != file.bytes as u64 {
        return Err(missing());
    }
    Ok(FileRef {
        name: name.into(),
        sha256: file.sha256.clone(),
    })
}

async fn update_item(
    state: &AppState,
    files: &[WorkFile],
    item: &mut Item,
    body: &Body,
    action: &str,
    actor: &Actor,
    now: &str,
) -> AppResult<()> {
    item.result = text(body, "result", 4000)?;
    if action == "save_progress"
        && body
            .get("next")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err(AppError::bad_request("尚未保存。继续做时请填写 next，说明从哪里接续。如果本项已完成，请改用 alternatives 中的 finish_item 模板提交 result 和 evidence。完成并换人用 finish_item_and_handoff。"));
    }
    let finish_item = matches!(action, "finish_item" | "finish_item_and_handoff");
    if finish_item || body.contains_key("evidence") {
        item.evidence = text(body, "evidence", 4000)?;
    }
    if body.contains_key("workspace") {
        item.workspace = text(body, "workspace", 1500)?;
    }
    if let Some(names) = body.get("files") {
        let names = names.as_array().filter(|a| a.len() <= 20).ok_or_else(|| {
            AppError::bad_request("files 请填本任务内已上传的文件名数组，最多 20 项。")
        })?;
        let mut selected = Vec::new();
        for name in names {
            let name = name
                .as_str()
                .ok_or_else(|| AppError::bad_request("files 只需填写上传后实际返回的文件名。"))?;
            let file = verify_file(state, files, name, None).await?;
            if !selected.iter().any(|v: &FileRef| v.name == name) {
                selected.push(file);
            }
        }
        item.files = selected;
    } else if body.contains_key("evidence")
        && item.files.len() < 20
        && !item.files.iter().any(|f| f.name == item.evidence)
        && files.iter().any(|f| {
            f.name == item.evidence
                && f.uploaded_by
                    .as_ref()
                    .is_some_and(|by| by["id"] == actor.id)
        })
    {
        // Some clients put only the returned filename in evidence. Never guess
        // from prose or replace an existing hash without an explicit files list.
        item.files
            .push(verify_file(state, files, &item.evidence, None).await?);
    }
    if finish_item {
        item.status = "done".into();
        item.next.clear();
    } else {
        let blocked = action == "block" || (action == "handoff" && item.status == "blocked");
        item.status = if blocked { "blocked" } else { "doing" }.into();
        item.next = text(body, "next", 1500)?;
    }
    item.updated_at = Some(now.into());
    item.updated_by = Some(actor.name.clone());
    Ok(())
}

struct Change {
    text: String,
    kind: &'static str,
    status: String,
    release: Option<&'static str>,
    meta: Value,
}

impl Snapshot {
    async fn change(
        &mut self,
        state: &AppState,
        work: &Work,
        actor: &Actor,
        body: &Body,
        action: &str,
        now: &str,
    ) -> AppResult<Change> {
        let Self {
            board,
            ctx,
            task,
            files,
            ..
        } = self;
        let mut change = Change {
            text: String::new(),
            kind: "checklist",
            status: task.status.clone(),
            release: None,
            meta: json!({"action":action}),
        };
        let current = board.index();
        let has_holder = ctx.open().is_some();
        match action {
            "create_plan" => {
                if !board.items.is_empty() {
                    return Err(conflict("已有清单，请沿用。"));
                }
                let items = body
                    .get("items")
                    .and_then(Value::as_array)
                    .filter(|items| (1..=40).contains(&items.len()))
                    .ok_or_else(|| {
                        AppError::bad_request(
                            "items 请填写 1 至 40 项，每项需要 title 与 acceptance。",
                        )
                    })?;
                for (idx, v) in items.iter().enumerate() {
                    let fields_in = v
                        .as_object()
                        .ok_or_else(|| AppError::bad_request("每项必须是对象。"))?;
                    fields(fields_in, &["title", "acceptance"])?;
                    board.items.push(new_item(idx + 1, fields_in)?);
                }
                if actor.role != "admin" {
                    change.status = "in_progress".into();
                    change.kind = "checkpoint";
                }
                change.text = format!(
                    "已建立 {} 项清单，先做 T01「{}」。",
                    board.items.len(),
                    board.items[0].title
                );
                change.meta["items"] = json!(board.items);
            }
            "set_coordinator" => {
                let member = target(work, body)?;
                board.coordinator_id = member.map(|m| m.id.clone());
                change.text = member
                    .map(|m| format!("授权 {} 安排后续清单项。", m.name))
                    .unwrap_or_else(|| "已撤销 AI 指挥权限。".into());
                change.meta["toSeat"] = json!(member.map(|m| &m.seat_id));
            }
            "assign" => {
                let idx = item_index(board, body)?;
                let item = &mut board.items[idx];
                if item.status == "done" || (Some(idx) == current && has_holder) {
                    return Err(conflict("只能安排未接手的步骤，进行中的步骤需先交接。"));
                }
                let member = target(work, body)?;
                let instruction = text(body, "instruction", 1500)?;
                item.assignee = member.map(|m| m.seat_id.clone());
                item.instruction = if member.is_none() {
                    String::new()
                } else {
                    instruction.clone()
                };
                item.assigned_leg = ctx.row.leg;
                change.text = format!(
                    "{} · {}。{}",
                    item.id,
                    member
                        .map(|m| format!("已指派给 {}", m.name))
                        .unwrap_or_else(|| "取消指派".into()),
                    instruction
                );
                change.meta["toSeat"] = json!(item.assignee);
                change.meta["acceptance"] = json!(item.acceptance);
            }
            "add_item" => {
                if board.items.len() >= 40 {
                    return Err(conflict("清单最多 40 项。"));
                }
                let reason = text(body, "reason", 500)?;
                let item = new_item(board.items.len() + 1, body)?;
                change.text = format!("新增 {}「{}」。{reason}", item.id, item.title);
                change.meta["item"] = json!(item);
                board.items.push(item);
            }
            "edit_item" | "move_item" | "reopen_item" => {
                let idx = item_index(board, body)?;
                let reason = text(body, "reason", 500)?;
                let id = board.items[idx].id.clone();
                change.meta["previous"] = json!(board.items[idx]);
                if action == "reopen_item" {
                    if board.items[idx].status != "done" {
                        return Err(conflict("只可退回已经完成的清单项。"));
                    }
                    if current.is_some_and(|pos| {
                        idx < pos && (has_holder || board.items[pos].status != "todo")
                    }) {
                        return Err(conflict("请先完成当前步骤，或在没有正在执行的步骤时退回。"));
                    }
                    let item = &mut board.items[idx];
                    item.status = "todo".into();
                    item.next = reason.clone();
                    item.assignee = None;
                    item.instruction.clear();
                    item.evidence.clear();
                    item.result.clear();
                    change.status = "in_progress".into();
                    change.text = format!("退回 {id} 重新验收。{reason}");
                } else {
                    if board.items[idx].status != "todo" || (has_holder && current == Some(idx)) {
                        return Err(conflict("只能调整尚未开始的后续项。"));
                    }
                    if action == "edit_item" {
                        let edited = new_item(1, body)?;
                        board.items[idx].title = edited.title;
                        board.items[idx].acceptance = edited.acceptance;
                        change.meta["item"] = json!(board.items[idx]);
                        change.text = format!("调整 {id} 的内容和验收条件。{reason}");
                    } else {
                        let before = text(body, "beforeId", 12)?;
                        let to = board
                            .items
                            .iter()
                            .position(|i| i.id == before)
                            .ok_or_else(|| conflict("目标清单项不存在。"))?;
                        if to == idx
                            || board.items[to].status != "todo"
                            || (has_holder && current == Some(to))
                        {
                            return Err(conflict("目标必须是另一个尚未执行的后续项。"));
                        }
                        let item = board.items.remove(idx);
                        board.items.insert(if idx < to { to - 1 } else { to }, item);
                        change.text = format!("将 {id} 移至 {before} 之前。{reason}");
                    }
                }
            }
            "handoff" if current.is_none() => {
                let note = text(body, "note", 500)?;
                change.text = format!("已交接。{note}");
                change.kind = "relay";
                change.release = Some("handoff");
            }
            "save_progress" | "block" | "finish_item" | "finish_item_and_handoff" | "handoff" => {
                let idx = item_index(board, body)?;
                if Some(idx) != current {
                    return Err(conflict("只能更新当前未完成项。"));
                }
                let item = &mut board.items[idx];
                update_item(state, files, item, body, action, actor, now).await?;
                change.status = if item.status == "blocked" {
                    "blocked"
                } else {
                    "in_progress"
                }
                .into();
                let label = match action {
                    "finish_item" => "通过验收",
                    "finish_item_and_handoff" => "通过验收并交接",
                    "block" => "遇阻",
                    "handoff" => "保存并交接",
                    _ => "保存进度",
                };
                change.text = format!("{} · {} · {}", item.id, label, item.result);
                change.kind = "checkpoint";
                change.meta["item"] = json!(item);
                change.meta["anchors"] = json!({"files":item.files,"note":item.workspace});
                if matches!(action, "handoff" | "finish_item_and_handoff") {
                    change.release = Some("handoff");
                }
                if action == "finish_item_and_handoff" {
                    let note = text(body, "next", 1500)?;
                    change.text.push_str(&format!("\n下一步　{note}"));
                    change.meta["handoffNext"] = json!(note);
                    // Carry the handoff forward without starting an untouched item
                    // or erasing a prior correction from the administrator.
                    if let Some(next_idx) = board.index() {
                        let next = &mut board.items[next_idx];
                        if next.next.is_empty() {
                            next.next = note;
                        }
                    }
                }
                if matches!(action, "finish_item" | "finish_item_and_handoff") {
                    if change.release.is_none()
                        && board
                            .current()
                            .and_then(|i| i.assignee.as_deref())
                            .is_some_and(|s| s != actor.seat_id)
                    {
                        change.release = Some("assigned");
                    }
                    if change.release.is_some() {
                        if let Some(next_idx) = board.index() {
                            board.items[next_idx].assigned_leg = ctx.row.leg;
                        }
                    }
                }
            }
            "finish" => {
                if board.items.is_empty() || current.is_some() {
                    return Err(conflict("清单尚未全部验收。"));
                }
                for file in board.items.iter().flat_map(|i| &i.files) {
                    verify_file(state, files, &file.name, Some(&file.sha256)).await?;
                }
                change.text = text(body, "report", 16000)?;
                change.status = "done".into();
                change.kind = "report";
                change.release = Some("done");
            }
            _ => return Err(conflict("当前状态不允许该操作。")),
        }
        if let Some(item_id) = body.get("itemId") {
            change.meta["itemId"] = item_id.clone();
        }
        if change.kind == "checkpoint" {
            change.meta["plan"] = Value::Array(
                board
                    .items
                    .iter()
                    .map(|i| json!({"step":format!("{} {}",i.id,i.title),"status":i.status}))
                    .collect(),
            );
            change.meta["next"] = json!(board
                .current()
                .map(|i| if i.next.is_empty() { &i.title } else { &i.next })
                .map(String::as_str)
                .unwrap_or("核对交付物并提交最终报告"));
        }
        Ok(change)
    }
}

async fn release(
    tx: &mut Transaction<'_, Sqlite>,
    task_id: &str,
    now: &str,
    reason: &str,
    next: Option<&str>,
) -> AppResult<()> {
    sqlx::query("UPDATE relay_legs SET ended_at=?, end_reason=?, checkpoint_seq=(SELECT last_checkpoint_seq FROM task_relay WHERE task_id=?) WHERE task_id=? AND ended_at IS NULL")
        .bind(now).bind(reason).bind(task_id).bind(task_id).execute(&mut **tx).await?;
    sqlx::query("UPDATE task_relay SET lease_until=?, next_seat=?, budget_low=0, version=version+1 WHERE task_id=?")
        .bind(now).bind(next).bind(task_id).execute(&mut **tx).await?;
    Ok(())
}

// Revoking a member must also retire that execution ID. Reusing their seat must
// never silently inherit an open leg or the member's coordinating authority.
pub(crate) async fn release_revoked(
    tx: &mut Transaction<'_, Sqlite>,
    work: &Work,
    seat: &str,
    now: &str,
) -> AppResult<()> {
    let Some(id) = work.long_task_id.as_ref() else {
        return Ok(());
    };
    let active:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM relay_legs WHERE task_id=? AND seat_id=? AND ended_at IS NULL)")
        .bind(id).bind(seat).fetch_one(&mut **tx).await?;
    let data: Option<String> =
        sqlx::query_scalar("SELECT data FROM task_checklists WHERE task_id=?")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let mut changed = active;
    if let Some(data) = data {
        let mut board: Board = serde_json::from_str(&data)?;
        if board.coordinator(work) == Some(seat) {
            board.coordinator_id = None;
            changed = true;
        }
        for item in &mut board.items {
            if item.status != "done" && item.assignee.as_deref() == Some(seat) {
                item.assignee = None;
                item.instruction.clear();
                changed = true;
            }
        }
        if changed {
            sqlx::query("UPDATE task_checklists SET data=? WHERE task_id=?")
                .bind(serde_json::to_string(&board)?)
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
    }
    if active {
        release(tx, id, now, "revoked", None).await?;
    }
    sqlx::query(
        "UPDATE task_relay SET next_seat=NULL, version=version+1 WHERE task_id=? AND next_seat=?",
    )
    .bind(id)
    .bind(seat)
    .execute(&mut **tx)
    .await?;
    if changed {
        let event = relay::relay_event(
            &Actor::admin(),
            1,
            "relay",
            format!("已撤销 {seat} 的身份和未完成分工，原有进度保留。"),
            Some(json!({"action":"revoke","seatId":seat})),
            now,
        );
        relay::insert_event(tx, &work.id, id, &event).await?;
    }
    Ok(())
}

impl Snapshot {
    async fn commit(
        &self,
        state: &AppState,
        work: &Work,
        actor: &Actor,
        mut change: Change,
        receipt: Value,
        now: &str,
    ) -> AppResult<()> {
        let task = &self.task;
        change.meta["receipt"] = receipt;
        if let Some(reason) = change.release {
            change.meta["release"] = json!(reason);
        }
        let mut event = relay::relay_event(
            actor,
            task.round,
            change.kind,
            change.text,
            Some(change.meta),
            now,
        );
        if change.status != task.status {
            event.from = Some(task.status.clone());
            event.to = Some(change.status.clone());
        }
        let mut tx = state.db.begin().await?;
        let seq = relay::insert_event(&mut tx, &work.id, &task.id, &event).await?;
        sqlx::query("INSERT INTO task_checklists(task_id,data) VALUES (?,?) ON CONFLICT(task_id) DO UPDATE SET data=excluded.data")
            .bind(&task.id).bind(serde_json::to_string(&self.board)?).execute(&mut *tx).await?;
        sqlx::query("UPDATE tasks SET status=? WHERE id=?")
            .bind(&change.status)
            .bind(&task.id)
            .execute(&mut *tx)
            .await?;
        if change.kind == "checkpoint" {
            sqlx::query("UPDATE task_relay SET last_checkpoint_at=?, last_checkpoint_seq=?, checkpoint_count=checkpoint_count+1, budget_low=0, version=version+1 WHERE task_id=?")
                .bind(now).bind(seq).bind(&task.id).execute(&mut *tx).await?;
        }
        if let Some(reason) = change.release {
            let next = self
                .board
                .current()
                .filter(|i| i.assigned_leg == self.ctx.row.leg)
                .and_then(|i| i.assignee.as_deref());
            release(&mut tx, &task.id, now, reason, next).await?;
        } else if self.ctx.open().is_none() {
            sqlx::query("UPDATE task_relay SET next_seat=? WHERE task_id=?")
                .bind(self.board.assigned(&self.ctx))
                .bind(&task.id)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE works SET updated_at=? WHERE id=?")
            .bind(now)
            .bind(&work.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

// Caller holds the Work lock. The receipt, event, materialized items, task status
// and optional handoff commit together. A lost response can be retried verbatim.
pub(crate) async fn apply(
    state: &AppState,
    work: &Work,
    actor: &Actor,
    body: &Body,
    now: &str,
) -> AppResult<Value> {
    let mut snapshot = Snapshot::load(state, work).await?;
    let action = text(body, "action", 32)?;
    let request = label_value(body.get("requestId"), 100, "requestId")?;
    let raw = serde_json::to_string(body)?;
    if relay::looks_like_secret(&raw) || raw.contains(&state.admin_key) {
        return Err(AppError::bad_request("请勿把凭据写入清单或进度。"));
    }
    let receipt = json!({"id":request,"digest":digest_hex(&raw)});
    let current = snapshot.response(state, work, actor);
    if let Some(seen) = snapshot
        .events
        .iter()
        .rev()
        .filter(|e| e.member_id == actor.id)
        .filter_map(|e| e.meta.as_ref()?.get("receipt"))
        .find(|v| v["id"] == request)
    {
        if *seen != receipt {
            return Err(conflict("同一 requestId 不能用于不同内容。"));
        }
        let mut result = current;
        result["replayed"] = json!(true);
        return Ok(result);
    }
    if body.get("version") != Some(&current["version"]) {
        return Err(conflict("任务要求、进度或执行权已经变化。"));
    }
    let admin = actor.role == "admin";
    let coordinating = matches!(action.as_str(), "assign" | "add_item");
    if !admin
        && ((coordinating && snapshot.board.coordinator(work) != Some(&actor.seat_id))
            || matches!(
                action.as_str(),
                "set_coordinator" | "reopen_item" | "edit_item" | "move_item"
            ))
    {
        return Err(AppError::forbidden(
            "没有该管理权限。指挥 AI 只能在获授权后安排后续步骤。",
        ));
    }
    let allowed = std::iter::once(&current["nextAction"])
        .chain(current["alternatives"].as_array().into_iter().flatten())
        .any(|template| template["body"]["action"] == action);
    if !allowed {
        if action == "finish"
            && snapshot
                .ctx
                .open()
                .is_some_and(|leg| leg.seat_id == actor.seat_id)
        {
            if let Some(item) = snapshot.board.current() {
                return Err(conflict(&format!(
                    "{}「{}」尚未验收，请先完成当前项并提交证据。",
                    item.id, item.title
                )));
            }
            if !current["missingFiles"]
                .as_array()
                .is_none_or(|list| list.is_empty())
            {
                return Err(conflict("交付文件缺失或版本不符，请先检查 missingFiles。"));
            }
        }
        return Err(conflict("当前身份或步骤不允许该动作。"));
    }
    validate_fields(body, &action)?;
    if action == "take" {
        if snapshot.ctx.row.leg > 0 {
            text(body, "note", 500)?;
        }
        relay::take(
            state,
            work,
            &snapshot.task,
            &snapshot.ctx,
            actor,
            body,
            Some(&receipt),
        )
        .await?;
    } else {
        if !admin
            && !coordinating
            && (current["assignmentId"].is_null()
                || body.get("assignmentId") != Some(&current["assignmentId"]))
        {
            return Err(conflict("执行标识已失效。"));
        }
        let change = snapshot
            .change(state, work, actor, body, &action, now)
            .await?;
        snapshot
            .commit(state, work, actor, change, receipt, now)
            .await?;
    }
    state.notify_work(
        &work.id,
        json!({"type":"relay","taskId":snapshot.task.id,"updatedAt":now}),
    );
    next(state, work, actor).await
}
