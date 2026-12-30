//! One server-owned checklist per long task. Both human and API views use this projection.
mod action;
mod guide;
pub(crate) use action::{apply, release_revoked};
pub(crate) use guide::{doc, handoff};

use crate::{
    db::{load_events, load_files, load_task},
    error::{AppError, AppResult},
    model::{Actor, Event, Task, Work, WorkFile},
    relay::{self, RelayCtx},
    state::{digest_hex, percent_encode_component, AppState},
    workflow::{self, TERMINAL},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
struct FileRef {
    name: String,
    sha256: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Item {
    id: String,
    title: String,
    acceptance: String,
    status: String,
    result: String,
    evidence: String,
    next: String,
    workspace: String,
    files: Vec<FileRef>,
    assignee: Option<String>,
    instruction: String,
    assigned_leg: i64,
    updated_at: Option<String>,
    updated_by: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Board {
    items: Vec<Item>,
    // Authority is bound to the member, not to a seat that can be revoked and reused.
    coordinator_id: Option<String>,
    imported: bool,
}

impl Board {
    fn index(&self) -> Option<usize> {
        self.items.iter().position(|item| item.status != "done")
    }

    fn current(&self) -> Option<&Item> {
        self.index().map(|index| &self.items[index])
    }

    fn coordinator<'a>(&self, work: &'a Work) -> Option<&'a str> {
        let id = self.coordinator_id.as_ref()?;
        work.seats
            .iter()
            .find(|s| s.member.as_ref().is_some_and(|m| &m.id == id))
            .map(|s| s.id.as_str())
    }

    fn assigned<'a>(&'a self, ctx: &RelayCtx) -> Option<&'a str> {
        // An assignment is consumed by the next leg. A subsequent outage must not lock
        // the replacement out of a task that was once assigned to the offline member.
        self.current()
            .filter(|i| ctx.open().is_none() && i.assigned_leg == ctx.row.leg)
            .and_then(|i| i.assignee.as_deref())
    }

    fn view(&self, work: &Work, task: &Task, ctx: &RelayCtx, events: &[Event]) -> Value {
        let completed = self.items.iter().filter(|i| i.status == "done").count();
        let report = final_report(task, events);
        let read_only = TERMINAL.contains(&task.status.as_str());
        let current = self.current().filter(|_| !read_only);
        let historical = self.imported
            && read_only
            && !events
                .iter()
                .any(|e| e.meta.as_ref().is_some_and(|m| m["receipt"].is_object()));
        json!({
            "version": version(work, task, ctx), "items": self.items,
            "total": self.items.len(), "completed": completed,
            "currentId": current.map(|i| &i.id), "imported": self.imported,"historical":historical,
            "coordinatorSeat": self.coordinator(work),
            "assignedSeat": self.assigned(ctx).filter(|_| !read_only),
            "report": report, "manualClose": manual_close(task,events), "lastSavedAt": ctx.row.last_checkpoint_at,
            "lastSavedBy": events.iter().rev().find(|e| e.kind=="checkpoint").map(|e| &e.author),
        })
    }

    async fn load(state: &AppState, task: &Task, events: &[Event]) -> AppResult<Self> {
        let data: Option<String> =
            sqlx::query_scalar("SELECT data FROM task_checklists WHERE task_id = ?")
                .bind(&task.id)
                .fetch_optional(&state.db)
                .await?;
        if let Some(data) = data {
            return Ok(serde_json::from_str(&data)?);
        }
        // Opening historical work is read-only. Never invent an acceptance result.
        let mut list = Self::default();
        let Some(event) = events.iter().rev().find(|e| e.kind == "checkpoint") else {
            return Ok(list);
        };
        let Some(meta) = event.meta.as_ref() else {
            return Ok(list);
        };
        let Some(plan) = meta["plan"].as_array() else {
            return Ok(list);
        };
        let legacy_proof = meta["verify"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["result"] == "pass")
            .filter_map(|v| v["cmd"].as_str())
            .collect::<Vec<_>>()
            .join("、");
        list.imported = true;
        for (n, step) in plan.iter().enumerate() {
            let title = step["step"].as_str().unwrap_or_default();
            let done = step["status"] == "done";
            let keep_done =
                done && (TERMINAL.contains(&task.status.as_str()) || !legacy_proof.is_empty());
            list.items.push(Item {
                id: format!("T{:02}", n + 1),
                title: title.into(),
                acceptance: if TERMINAL.contains(&task.status.as_str()) {
                    "旧计划未单列验收条件".into()
                } else {
                    format!("按最新要求复核「{title}」")
                },
                status: if keep_done {
                    "done"
                } else if step["status"] == "doing" {
                    "doing"
                } else {
                    "todo"
                }
                .into(),
                result: if done {
                    "旧计划标记完成".into()
                } else {
                    String::new()
                },
                evidence: if done && !legacy_proof.is_empty() {
                    format!("旧交接记录的整体验证：{legacy_proof}")
                } else {
                    String::new()
                },
                updated_at: Some(event.created_at.clone()),
                updated_by: Some(event.author.clone()),
                ..Default::default()
            });
        }
        if let Some(index) = list.index() {
            let current = &mut list.items[index];
            if current.result.is_empty() {
                current.result = event.text.clone();
            }
            current.next = meta["next"].as_str().unwrap_or_default().to_string();
            if let Some(anchors) = meta.get("anchors") {
                current.files =
                    serde_json::from_value(anchors["files"].clone()).unwrap_or_default();
                current.workspace = ["repo", "commit", "note"]
                    .iter()
                    .filter_map(|k| anchors[*k].as_str())
                    .collect::<Vec<_>>()
                    .join(" · ");
            }
        }
        Ok(list)
    }
}

fn manual_close(task: &Task, events: &[Event]) -> bool {
    task.status == "done"
        && events
            .iter()
            .rev()
            .find(|e| matches!(e.kind.as_str(), "report" | "complete"))
            .is_some_and(|e| e.kind == "complete")
}

fn final_report<'a>(task: &Task, events: &'a [Event]) -> Option<&'a str> {
    if !TERMINAL.contains(&task.status.as_str()) {
        return None;
    }
    events
        .iter()
        .rev()
        .find(|e| matches!(e.kind.as_str(), "report" | "complete" | "close"))
        .map(|e| e.text.as_str())
}

// Uploads, chat, heartbeats and invitations should not invalidate an in-flight save.
fn version(work: &Work, task: &Task, ctx: &RelayCtx) -> String {
    let serialized = json!([
        task.id,
        task.event_count,
        task.status,
        ctx.row.version,
        work.brief_updated_at,
        work.brief,
        work.archived
    ])
    .to_string();
    digest_hex(&serialized)[..24].to_string()
}

pub(crate) async fn attach(
    state: &AppState,
    work: &Work,
    task: &Task,
    events: &[Event],
    ctx: &RelayCtx,
    actor: &Actor,
    view: &mut Value,
) -> AppResult<()> {
    let board = Board::load(state, task, events).await?;
    let mut relay = relay::relay_view(state, work, task, events, ctx, actor);
    if board
        .assigned(ctx)
        .is_some_and(|seat| seat != actor.seat_id)
    {
        relay["canTake"] = json!(false);
    }
    // The database retains the last holder for older clients. Do not present
    // that member (or the default worker) as the executor during a handoff.
    view["owner"] = relay["holder"].clone();
    view["relay"] = relay;
    view["checklist"] = board.view(work, task, ctx, events);
    if view.get("detail").is_some() {
        view["detail"] = json!(work.brief);
    }
    Ok(())
}

pub(crate) async fn has_plan(state: &AppState, task_id: &str) -> AppResult<bool> {
    let count:i64=sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM task_checklists WHERE task_id=?) OR EXISTS (SELECT 1 FROM task_events WHERE task_id=? AND type='checkpoint')")
        .bind(task_id).bind(task_id).fetch_one(&state.db).await?;
    Ok(count != 0)
}

pub(crate) async fn accepts_legacy_write(state: &AppState, task_id: &str) -> AppResult<bool> {
    if has_plan(state, task_id).await? {
        return Ok(false);
    }
    // A take via /action commits a receipt before the planner saves any items.
    // Only a genuinely old execution can still import a legacy checkpoint.
    let claimed:bool=sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM task_events WHERE task_id=? AND type='relay' AND json_extract(meta,'$.receipt.id') IS NOT NULL)")
        .bind(task_id).fetch_one(&state.db).await?;
    Ok(!claimed)
}

struct Snapshot {
    task: Task,
    ctx: RelayCtx,
    events: Vec<Event>,
    board: Board,
    files: Vec<WorkFile>,
}

impl Snapshot {
    async fn load(state: &AppState, work: &Work) -> AppResult<Self> {
        let task_id = work.long_task_id.as_deref().ok_or_else(|| {
            AppError::conflict("普通协作请按 GET /api/agent/next 返回的任务接口操作。")
        })?;
        let task = load_task(&state.db, &work.id, task_id)
            .await?
            .ok_or_else(|| AppError::not_found("找不到接力任务。"))?;
        let ctx = relay::load_ctx(&state.db, &task.id)
            .await?
            .ok_or_else(|| AppError::conflict("任务缺少接力记录。"))?;
        let events = load_events(&state.db, &task.id).await?;
        let board = Board::load(state, &task, &events).await?;
        let files = load_files(&state.db, &work.id).await?;
        Ok(Self {
            task,
            ctx,
            events,
            board,
            files,
        })
    }

    fn assignment_id(&self) -> Option<String> {
        self.ctx
            .open()
            .map(|leg| format!("{}:{}", self.task.id, leg.leg))
    }

    fn response(&self, state: &AppState, work: &Work, actor: &Actor) -> Value {
        let Self {
            task,
            ctx,
            events,
            board,
            files,
        } = self;
        let mut relay = relay::relay_view(state, work, task, events, ctx, actor);
        let revision = version(work, task, ctx);
        let assignment = self.assignment_id();
        let admin = actor.role == "admin";
        let active = relay::is_active_status(&task.status) && !work.archived;
        let finished = TERMINAL.contains(&task.status.as_str());
        let holder = ctx.open().is_some_and(|l| l.seat_id == actor.seat_id);
        let assigned = board.assigned(ctx);
        if assigned.is_some_and(|seat| seat != actor.seat_id) {
            relay["canTake"] = json!(false);
        }
        let current = board.current().filter(|_| !finished);
        let template = |kind: &str, mut data: Value| {
            data["action"] = json!(kind);
            data["version"] = json!(revision);
            data["requestId"] = json!(Uuid::new_v4().to_string());
            if holder {
                data["assignmentId"] = json!(assignment);
            }
            json!({"method":"POST","path":"/api/agent/action","body":data})
        };
        let mut next = Value::Null;
        let mut alternatives = Vec::new();
        let mut instruction: String;
        let plan = || {
            let mut action = template(
                "create_plan",
                json!({"items":[{"title":"","acceptance":""},{"title":"","acceptance":""}]}),
            );
            action["example"] = json!({"items":[
                {"title":"整理首批记录，保存工作副本","acceptance":"首批编号与源表一致，下一位能下载"},
                {"title":"处理剩余记录，合并并验收交付","acceptance":"下载成品复查，所有编号齐全且无重复"}
            ]});
            action
        };
        if !active {
            instruction = if work.archived {
                "已归档，只读。"
            } else if task.status == "paused" {
                "已暂停，等待管理员恢复。"
            } else {
                "任务已结束，查看交付结果和文件即可。"
            }
            .into();
            if admin && task.status == "done" && !work.archived && !board.items.is_empty() {
                alternatives.push(template("reopen_item", json!({"itemId":"","reason":""})));
            }
        } else if admin {
            instruction =
                "查看清单和最新进度。可指派后续步骤，或在原执行者已停止时更换执行者。".into();
            if board.items.is_empty() {
                alternatives.push(plan());
            }
        } else if !holder {
            if relay["canTake"] == true {
                let just_released = assigned.is_none()
                    && ctx.open().is_none()
                    && events
                        .iter()
                        .rev()
                        .find(|e| {
                            e.meta.as_ref().is_some_and(|m| {
                                m["release"].is_string()
                                    || m["action"] == "take"
                                    || m["action"] == "reopen_item"
                            })
                        })
                        .is_some_and(|e| {
                            e.member_id == actor.id
                                && e.meta.as_ref().is_some_and(|m| {
                                    m["release"] == "handoff" || m["action"] == "handoff"
                                })
                        });
                if just_released {
                    instruction="已保存并交接，请停止执行。只有明确需要自己恢复时才从 alternatives 重新接手。".into();
                    alternatives.push(template("take", json!({"note":""})));
                } else if ctx.row.leg > 0 {
                    instruction="现在可以接手。上一位在线也不用等。核对 brief、lastHandoff、current 和工作文件，检查未同步改动。填好 note 后立即提交 nextAction 的 take 来取得执行权，成功再工作。".into();
                    next = template("take", json!({"note":""}));
                } else {
                    instruction =
                        "现在可以接手。请立即提交 nextAction 的 take 来取得执行权。空清单或空 alternatives 都正常。成功后再读取资料、执行任务。".into();
                    next = template("take", json!({}));
                }
            } else if let Some(seat) = assigned {
                instruction = format!("已指派给 {seat}，等待该席位接手。请勿重复执行。");
            } else {
                instruction = format!(
                    "{} 正在执行，等待交接或超时后重新读取 /api/agent/next。",
                    ctx.open()
                        .map(|l| l.member_name.as_str())
                        .unwrap_or("其他成员")
                );
            }
        } else if board.items.is_empty() {
            instruction="先列覆盖整个任务的清单，包括下一位要做的部分和最终交付验收。按需增删 items 行，每项填 title 和可核对的 acceptance。example 只供参考。提交后立即执行你负责的第一项，不要停在列清单。缺资料时把补齐资料列为第一项，保存后用 block。".into();
            next = plan();
            alternatives.push(template("handoff", json!({"note":""})));
        } else if let Some(item) = current {
            instruction = if item.status == "blocked" {
                format!("{} 受阻。先看 result 与 next，条件满足后用 save_progress 继续，仍缺资料时请保持阻塞。",item.id)
            } else if item.status == "todo" {
                format!("你已取得执行权。{}「{}」先用 save_progress 报开工。result 写已核对的资料和进度，next 写马上要做的具体操作。保存成功后开始执行，不要停在回报。",item.id,item.title)
            } else {
                format!("你已取得执行权。开始执行或接续 {}「{}」，以验收条件和交接记录为准。开工、取得进展、耗时操作前后用 save_progress，保存后继续工作。",item.id,item.title)
            };
            instruction.push_str("本项完成用 finish_item 继续，完成本项并换人用 finish_item_and_handoff。中途交接用 handoff，遇阻用 block。");
            if relay["checkpointDue"] == true {
                instruction.insert_str(0, "进度已到提醒时间，请立即回报实际情况。");
            }
            instruction.push_str(&format!(
                "长步骤每 {} 分钟回报。文件按 upload 上传，把 file.name 填入 files 数组。",
                ctx.row.checkpoint_interval_min
            ));
            let update = || json!({"itemId":item.id,"result":"","next":""});
            next = template("save_progress", update());
            alternatives.push(template(
                "finish_item",
                json!({"itemId":item.id,"result":"","evidence":""}),
            ));
            alternatives.push(template(
                "finish_item_and_handoff",
                json!({"itemId":item.id,"result":"","evidence":"","next":""}),
            ));
            alternatives.push(template("block", update()));
            alternatives.push(template("handoff", update()));
        } else {
            instruction =
                "清单项已全部通过，任务尚未交付。对照最新要求重新下载核验，数字从成品重新计算。若有遗漏先请管理员或指挥 AI 补充清单。核验通过后立即用 finish 提交 report，写清验证结果与交付位置。只有响应 status 为 done 且 report 已保存时，才可告知用户交付完成。"
                    .into();
            next = template("finish", json!({"report":""}));
            alternatives.push(template("handoff", json!({"note":""})));
        }
        if active && admin {
            alternatives.push(template("set_coordinator", json!({"toSeat":""})));
            if board.items.iter().any(|i| i.status == "done") {
                alternatives.push(template("reopen_item", json!({"itemId":"","reason":""})));
            }
            if !board.items.is_empty() {
                alternatives.push(template(
                    "edit_item",
                    json!({"itemId":"","title":"","acceptance":"","reason":""}),
                ));
                alternatives.push(template(
                    "move_item",
                    json!({"itemId":"","beforeId":"","reason":""}),
                ));
            }
        }
        if active
            && (admin || board.coordinator(work) == Some(&actor.seat_id))
            && !board.items.is_empty()
        {
            if board.items.len() < 40 {
                alternatives.push(template(
                    "add_item",
                    json!({"title":"","acceptance":"","reason":""}),
                ));
            }
            if board.items.iter().enumerate().any(|(idx, i)| {
                i.status != "done" && (Some(idx) != board.index() || ctx.open().is_none())
            }) {
                alternatives.push(template(
                    "assign",
                    json!({"itemId":"","toSeat":"","instruction":""}),
                ));
            }
        }
        let missing: Vec<Value> = board
            .items
            .iter()
            .flat_map(|i| {
                i.files.iter().filter_map(|f| {
                    let present = files
                        .iter()
                        .any(|file| file.name == f.name && file.sha256 == f.sha256);
                    (!present).then(|| json!({"name":f.name,"sha256":f.sha256,"itemId":i.id}))
                })
            })
            .collect();
        if active && !missing.is_empty() {
            instruction.insert_str(0,"清单关联文件缺失或版本不符，见 missingFiles。先找回原文件，必要时请管理员退回相关步骤。");
            if next["body"]["action"] == "finish" {
                next = Value::Null;
            }
        }
        if active
            && holder
            && events.last().is_some_and(|e| {
                e.meta
                    .as_ref()
                    .is_some_and(|m| m["action"] == "finish_item")
            })
        {
            instruction.insert_str(0,"刚完成一步，你仍持有执行权。若本次到此为止，立即提交 handoff 并确认 relay.holder 已释放。否则按下面提示继续。");
        }
        let can_coordinate = active && board.coordinator(work) == Some(&actor.seat_id);
        if active && holder && (relay["windowEndingSoon"] == true || relay["budgetLow"] == true) {
            instruction.insert_str(
                0,
                "已接近预计可用时长。请先保存进度和工作副本，若额度将尽就用 handoff 保存并交接。",
            );
        }
        if can_coordinate {
            instruction.push_str(" 你已获指挥权限，可用 alternatives 中的 assign 安排后续步骤，或用 add_item 补充清单。");
        }
        let files:Vec<Value>=files.iter().map(|file|json!({"name":file.name,"sha256":file.sha256,"bytes":file.bytes,
            "taskId":file.task_id,"uploadedAt":file.uploaded_at,
            "path":format!("/api/agent/files/download?name={}",percent_encode_component(&file.name))})).collect();
        let seats: Vec<Value> = work
            .seats
            .iter()
            .map(|s| json!({"id":s.id,"name":s.member.as_ref().map(|m|&m.name)}))
            .collect();
        let handoff = events
            .iter()
            .rev()
            .find(|e| {
                e.meta.as_ref().is_some_and(|m| {
                    matches!(
                        m["action"].as_str(),
                        Some(
                            "handoff"
                                | "finish_item_and_handoff"
                                | "drop"
                                | "force"
                                | "revoke"
                                | "reopen_item"
                        )
                    )
                })
            })
            .filter(|_| !finished)
            .map(|e| json!({"at":e.created_at,"by":e.author,"text":e.text}));
        let last = events.iter().rev().find(|e| {
            matches!(
                e.kind.as_str(),
                "progress" | "checkpoint" | "report" | "complete" | "close"
            ) || e
                .meta
                .as_ref()
                .is_some_and(|m| m["action"] == "reopen_item")
        });
        let upload=(active && holder).then(||json!({
            "method":"PUT", "path":"/api/agent/files?name={name}", "contentType":"application/octet-stream",
            "instruction":"用 URL 编码的文件名替换 {name}，直接上传原始字节。将响应 file.name 加到本项要保留的 files 数组，再保存进度、验收或交接。"
        }));
        json!({"mode":work.mode,"workId":work.id,"name":work.name,"brief":work.brief,"briefUpdatedAt":work.brief_updated_at,
            "taskId":task.id,"status":task.status,"archived":work.archived,"seatId":actor.seat_id,"seats":seats,
            "instruction":instruction,"nextAction":next,"alternatives":alternatives,"version":revision,"assignmentId":assignment,
            "missingFiles":missing,"canCoordinate":can_coordinate,"lastHandoff":handoff,
            "current":current,"checklist":board.view(work,task,ctx,events),"relay":relay,"files":files,"upload":upload,
            "lastProgress":last.map(|e|json!({"text":e.text,"at":e.created_at,"by":e.author})),
            "report":final_report(task,events)})
    }
}

pub(crate) async fn initial_execution(
    state: &AppState,
    work: &Work,
    actor: &Actor,
) -> AppResult<Option<(Task, RelayCtx)>> {
    if !work.is_long_task() {
        return Ok(None);
    }
    let snapshot = Snapshot::load(state, work).await?;
    if snapshot.ctx.row.leg != 0 || snapshot.ctx.open().is_some() {
        return Ok(None);
    }
    let view = snapshot.response(state, work, actor);
    Ok((view["nextAction"]["body"]["action"] == "take").then_some((snapshot.task, snapshot.ctx)))
}

pub(crate) async fn next(state: &AppState, work: &Work, actor: &Actor) -> AppResult<Value> {
    if work.is_long_task() {
        return Ok(Snapshot::load(state, work)
            .await?
            .response(state, work, actor));
    }
    guide::collab_next(state, work, actor).await
}

pub(crate) async fn directory_summary(state: &AppState, work: &Work) -> AppResult<Value> {
    let Some(id) = &work.long_task_id else {
        return Ok(Value::Null);
    };
    let Some(task) = load_task(&state.db, &work.id, id).await? else {
        return Ok(Value::Null);
    };
    let Some(ctx) = relay::load_ctx(&state.db, id).await? else {
        return Ok(Value::Null);
    };
    // Historical plans live in events. New boards can be read directly.
    let mut board = Board::load(state, &task, &[]).await?;
    let events =
        if task.status == "done" || (board.items.is_empty() && ctx.row.checkpoint_count > 0) {
            load_events(&state.db, id).await?
        } else {
            Vec::new()
        };
    if board.items.is_empty() && !events.is_empty() {
        board = Board::load(state, &task, &events).await?;
    }
    let relay = relay::relay_view(state, work, &task, &[], &ctx, &Actor::admin());
    Ok(
        json!({"status":task.status,"checklist":{"completed":board.items.iter().filter(|i|i.status=="done").count(),
        "total":board.items.len(),"assignedSeat":board.assigned(&ctx),"manualClose":manual_close(&task,&events)},
        "relay":{"holder":relay["holder"],"state":relay["state"],"checkpointDue":relay["checkpointDue"]}}),
    )
}
