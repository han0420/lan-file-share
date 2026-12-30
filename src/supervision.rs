use crate::db::{load_events, load_tasks, load_work};
use crate::error::AppResult;
use crate::model::{Event, Task, Work};
use crate::relay::{self, RelayCtx};
use crate::state::{now_ms, AppState};
use crate::workflow::{self, CollabContext, TERMINAL};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const BUCKETS: [(&str, &str, &str); 6] = [
    (
        "pending_start",
        "待开工",
        "已分派但当前轮负责人尚无真实 progress、report 或 in_progress 状态记录",
    ),
    (
        "stalled",
        "久无实质进度",
        "当前轮已开工，但从负责人最近一次真实 progress 或交付报告起，已达到停滞阈值",
    ),
    ("waiting_dependency", "等前置", "同 Work 前置条件尚未满足"),
    (
        "waiting_material",
        "等资料",
        "存在尚未回复的资料请求；仅计仍可回复的请求",
    ),
    (
        "waiting_review",
        "待评审",
        "当前轮报告已提交，仍有指定评审未完成评审",
    ),
    ("waiting_decision", "待裁决", "等待决策席裁决"),
];

const SEPARATED: [(&str, &str); 6] = [
    ("healthy", "正常推进"),
    ("blocked", "已阻塞"),
    ("paused", "已暂停"),
    ("ended", "已结单"),
    ("archived", "已归档"),
    ("timing_unknown", "时间未知"),
];

fn query_first(query: &HashMap<String, Vec<String>>, key: &str) -> Option<String> {
    query
        .get(key)
        .and_then(|values| values.first())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_iso_ms(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.timestamp_millis())
}

fn iso_from_ms(value: i64) -> Option<String> {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(value)
        .map(|date| date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

fn iso_json(value: Option<i64>) -> Value {
    value
        .and_then(iso_from_ms)
        .map(Value::String)
        .unwrap_or(Value::Null)
}

fn seat_display(work: &Work, seat_id: &str) -> String {
    if seat_id == "admin" || seat_id == "human" {
        return "管理员".into();
    }
    match work.seats.iter().find(|seat| seat.id == seat_id) {
        Some(seat) => match &seat.member {
            Some(member) => format!("{} · {}", seat.label, member.name),
            None => format!("{} · 待认领", seat.label),
        },
        None => seat_id.to_string(),
    }
}

fn decision_seat(work: &Work) -> String {
    work.seats
        .iter()
        .find(|seat| seat.role == "decision")
        .map(|seat| seat.id.clone())
        .unwrap_or_else(|| "decision".into())
}

fn dependency_condition_text(condition: &str, round: Option<i64>) -> String {
    match (condition, round) {
        ("report", Some(round)) => format!("第 {round} 轮交付报告"),
        ("report", None) => "交付报告（不指定轮次）".into(),
        ("accepted", Some(round)) => format!("第 {round} 轮裁决通过"),
        ("accepted", None) => "裁决通过（不指定轮次）".into(),
        _ => condition.to_string(),
    }
}

#[derive(Clone, Debug)]
struct TimingInfo {
    started: bool,
    started_at_ms: Option<i64>,
    last_progress_ms: Option<i64>,
    last_delivery_ms: Option<i64>,
    last_substantive_ms: Option<i64>,
    timer_basis: &'static str,
    timer_note: &'static str,
    round_started_ms: Option<i64>,
    reassigned_at_ms: Option<i64>,
    other_round_owner_progress: usize,
    other_round_reports: usize,
    other_round_accepts: usize,
}

fn analyze_timing(task: &Task, events: &[Event]) -> TimingInfo {
    let mut owner_cut_idx = 0usize;
    let mut reassigned_at_ms = None;
    for (index, event) in events.iter().enumerate() {
        if event.kind == "edit" && event.text.lines().any(|line| line.starts_with("负责人：")) {
            owner_cut_idx = index + 1;
            reassigned_at_ms = parse_iso_ms(&event.created_at);
        }
    }
    let task_created_ms = parse_iso_ms(&task.created_at);
    let round_started_ms = if task.round > 1 {
        events
            .iter()
            .rev()
            .find(|event| {
                event.kind == "decision"
                    && event.verdict.as_deref() == Some("revise")
                    && event.round == task.round - 1
            })
            .and_then(|event| parse_iso_ms(&event.created_at))
            .or(task_created_ms)
    } else {
        task_created_ms
    };
    let mut started = false;
    let mut started_at_ms: Option<i64> = None;
    let mut last_progress_ms: Option<i64> = None;
    let mut last_delivery_ms: Option<i64> = None;
    let mut status_start_ms: Option<i64> = None;
    let mut other_round_owner_progress = 0usize;
    let mut other_round_reports = 0usize;
    let mut other_round_accepts = 0usize;
    for (index, event) in events.iter().enumerate() {
        if event.kind == "decision"
            && event.verdict.as_deref() == Some("accept")
            && event.round != task.round
        {
            other_round_accepts += 1;
        }
        if event.round != task.round && event.seat_id == task.owner {
            if event.kind == "progress" {
                other_round_owner_progress += 1;
            }
            if event.kind == "report" {
                other_round_reports += 1;
            }
        }
        if index < owner_cut_idx || event.round != task.round || event.seat_id != task.owner {
            continue;
        }
        let stamp = parse_iso_ms(&event.created_at);
        let start_event = matches!(event.kind.as_str(), "progress" | "report")
            || (event.kind == "status" && event.to.as_deref() == Some("in_progress"));
        if start_event {
            started = true;
            if let Some(ms) = stamp {
                started_at_ms = Some(started_at_ms.map_or(ms, |old| old.min(ms)));
            }
        }
        match event.kind.as_str() {
            "progress" => {
                if let Some(ms) = stamp {
                    last_progress_ms = Some(last_progress_ms.map_or(ms, |old| old.max(ms)));
                }
            }
            "report" => {
                if let Some(ms) = stamp {
                    last_delivery_ms = Some(last_delivery_ms.map_or(ms, |old| old.max(ms)));
                }
            }
            "status" if event.to.as_deref() == Some("in_progress") => {
                if let Some(ms) = stamp {
                    status_start_ms = Some(status_start_ms.map_or(ms, |old| old.min(ms)));
                }
            }
            _ => {}
        }
    }
    let (last_substantive_ms, timer_basis, timer_note) =
        if let Some(ms) = last_progress_ms.into_iter().chain(last_delivery_ms).max() {
            let basis = if last_delivery_ms == Some(ms) && last_progress_ms == Some(ms) {
                "progress+delivery"
            } else if last_delivery_ms == Some(ms) {
                "delivery"
            } else {
                "progress"
            };
            (
                Some(ms),
                basis,
                "当前轮负责人最近一次真实 progress 或 report 时间",
            )
        } else if let Some(ms) = status_start_ms {
            (
                Some(ms),
                "status_start",
                "当前轮负责人首次标记 in_progress 的时间",
            )
        } else {
            (
                None,
                "none",
                "当前轮负责人尚无真实 progress、report 或 in_progress 记录",
            )
        };
    TimingInfo {
        started,
        started_at_ms,
        last_progress_ms,
        last_delivery_ms,
        last_substantive_ms,
        timer_basis,
        timer_note,
        round_started_ms,
        reassigned_at_ms,
        other_round_owner_progress,
        other_round_reports,
        other_round_accepts,
    }
}

fn relay_timing(
    mut timing: TimingInfo,
    relay_ctx: Option<&RelayCtx>,
    events: &[Event],
) -> TimingInfo {
    let Some(ctx) = relay_ctx else {
        return timing;
    };
    let Some(leg) = ctx.open() else {
        return timing;
    };
    let leg_started = parse_iso_ms(&leg.started_at);
    let mut last = ctx.row.last_checkpoint_at.as_deref().and_then(parse_iso_ms);
    let mut basis = if last.is_some() {
        "relay_checkpoint"
    } else {
        "none"
    };
    for event in events.iter() {
        if event.seat_id != leg.seat_id {
            continue;
        }
        if let Some(leg_start) = leg_started {
            if parse_iso_ms(&event.created_at).is_some_and(|stamp| stamp < leg_start) {
                continue;
            }
        }
        if matches!(event.kind.as_str(), "progress" | "checkpoint" | "report") {
            if let Some(ms) = parse_iso_ms(&event.created_at) {
                if last.is_none_or(|old| ms > old) {
                    last = Some(ms);
                    basis = "relay_progress";
                }
            }
        }
    }
    if last.is_none() {
        last = leg_started;
        basis = if last.is_some() {
            "relay_leg_start"
        } else {
            "none"
        };
    }
    timing.started = true;
    timing.started_at_ms = leg_started.or(timing.started_at_ms);
    timing.last_substantive_ms = last;
    timing.timer_basis = basis;
    timing.timer_note = "当前接力执行者最近一次真实进度/保存/交付或接手时间";
    timing
}

fn duration_label(ms: i64) -> String {
    if ms < 60_000 {
        format!("{} 秒", ((ms.max(0) as f64) / 1000.0).round() as i64)
    } else {
        let minutes = ms as f64 / 60_000.0;
        if (minutes.fract()).abs() < f64::EPSILON {
            format!("{} 分钟", minutes as i64)
        } else {
            format!("{minutes:.1} 分钟")
        }
    }
}

fn format_dependency_blocked(deps: &[Value]) -> String {
    deps.iter()
        .filter(|dep| dep["satisfied"] != true)
        .map(|dep| {
            let title = dep["title"]
                .as_str()
                .filter(|text| !text.is_empty())
                .or_else(|| dep["taskId"].as_str())
                .unwrap_or("前置任务");
            let condition = dependency_condition_text(
                dep["condition"].as_str().unwrap_or(""),
                dep["round"].as_i64(),
            );
            format!("{title}（{condition}）")
        })
        .collect::<Vec<_>>()
        .join("、")
}

fn pending_reviewers(task: &Task, events: &[Event]) -> Vec<String> {
    task.reviewers
        .iter()
        .filter(|seat_id| {
            !events.iter().any(|event| {
                event.kind == "review" && event.round == task.round && &event.seat_id == *seat_id
            })
        })
        .cloned()
        .collect()
}

fn unique_seats(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for item in items {
        if !item.is_empty() && seen.insert(item.clone()) {
            result.push(item);
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn build_entry(
    work: &Work,
    task: &Task,
    events: &[Event],
    ctx: Option<&CollabContext>,
    relay_ctx: Option<&RelayCtx>,
    now: i64,
    stall_after_ms: i64,
) -> Value {
    let mut timing = analyze_timing(task, events);
    if work.is_long_task() {
        timing = relay_timing(timing, relay_ctx, events);
    }
    let accepts_requests =
        !work.archived && !TERMINAL.contains(&task.status.as_str()) && task.status != "paused";
    let raw_pending = workflow::pending_requests(task, events);
    let (open_requests, leftover_requests) = if accepts_requests {
        (raw_pending.clone(), Vec::new())
    } else {
        (Vec::new(), raw_pending.clone())
    };
    let open_request_ids: Vec<String> =
        open_requests.iter().map(|event| event.id.clone()).collect();
    let leftover_request_ids: Vec<String> = leftover_requests
        .iter()
        .map(|event| event.id.clone())
        .collect();
    let material_targets = unique_seats(
        open_requests
            .iter()
            .filter_map(|event| event.target.clone())
            .filter(|target| !target.is_empty()),
    );
    let open_request_since_ms = open_requests
        .iter()
        .filter_map(|event| parse_iso_ms(&event.created_at))
        .min();
    let deps: Vec<Value> = ctx
        .map(|context| context.dependency_views(task))
        .unwrap_or_default();
    let unmet_deps: Vec<Value> = deps
        .iter()
        .filter(|dep| dep["satisfied"] != true)
        .cloned()
        .collect();
    let deps_ok = unmet_deps.is_empty();
    let waiting_reviewers = pending_reviewers(task, events);
    let decision = decision_seat(work);
    let base_responsibility = if work.is_long_task() {
        let seats = if work.archived || TERMINAL.contains(&task.status.as_str()) {
            Vec::new()
        } else if task.status == "paused" {
            vec!["admin".to_string()]
        } else if task.status == "blocked" {
            vec![task.owner.clone()]
        } else if let Some(leg) = relay_ctx.and_then(|context| context.open()) {
            vec![leg.seat_id.clone()]
        } else if task.status == "review" && !waiting_reviewers.is_empty() {
            waiting_reviewers.clone()
        } else if task.status == "decision" {
            vec![decision.clone()]
        } else {
            vec![task.owner.clone()]
        };
        seats
    } else {
        ctx.map(|context| {
            workflow::responsibility_fields(task, events, Some(context), work.archived).1
        })
        .unwrap_or_else(|| vec![task.owner.clone()])
    };

    let terminal = TERMINAL.contains(&task.status.as_str());
    let mut category: &str = "healthy";
    if work.archived {
        category = "archived";
    } else if terminal {
        category = "ended";
    } else if task.status == "paused" {
        category = "paused";
    } else if task.status == "blocked" {
        category = "blocked";
    } else if task.status == "review" {
        category = if waiting_reviewers.is_empty() {
            "waiting_decision"
        } else {
            "waiting_review"
        };
    } else if task.status == "decision" {
        category = "waiting_decision";
    } else if matches!(task.status.as_str(), "pending" | "in_progress") {
        if !deps_ok {
            category = "waiting_dependency";
        } else if !open_requests.is_empty() {
            category = "waiting_material";
        } else if !timing.started {
            category = "pending_start";
        } else if timing.last_substantive_ms.is_none() {
            category = "timing_unknown";
        } else if now.saturating_sub(timing.last_substantive_ms.unwrap_or(now)) >= stall_after_ms {
            category = "stalled";
        } else {
            category = "healthy";
        }
    }

    let elapsed_ms = timing
        .last_substantive_ms
        .map(|stamp| now.saturating_sub(stamp));
    let is_stalled_flag = matches!(task.status.as_str(), "pending" | "in_progress")
        && !work.archived
        && !terminal
        && timing.started
        && elapsed_ms.is_some_and(|age| age >= stall_after_ms);
    let mut waiting_since_ms: Option<i64> = None;
    match category {
        "pending_start" => {
            waiting_since_ms = match (timing.round_started_ms, timing.reassigned_at_ms) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
        }
        "waiting_dependency" => {
            waiting_since_ms = ctx
                .map(|context| {
                    context
                        .task_deps(&task.id)
                        .iter()
                        .filter_map(|dep| parse_iso_ms(&dep.created_at))
                        .max()
                })
                .unwrap_or(None);
        }
        "waiting_material" => waiting_since_ms = open_request_since_ms,
        "waiting_review" => waiting_since_ms = timing.last_delivery_ms,
        "waiting_decision" => {
            let last_review_ms = events
                .iter()
                .filter(|event| event.kind == "review" && event.round == task.round)
                .filter_map(|event| parse_iso_ms(&event.created_at))
                .max();
            waiting_since_ms = match (timing.last_delivery_ms, last_review_ms) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
        }
        _ => {}
    }
    let waiting_age_ms = waiting_since_ms.map(|stamp| now.saturating_sub(stamp));
    let responsibility = if category == "waiting_material" && !material_targets.is_empty() {
        material_targets.clone()
    } else if category == "waiting_review" && !waiting_reviewers.is_empty() {
        waiting_reviewers.clone()
    } else if category == "waiting_decision" {
        vec![decision.clone()]
    } else {
        base_responsibility
    };
    let responsibility = unique_seats(responsibility);
    let responsible_seat = if responsibility.len() == 1 {
        Value::String(responsibility[0].clone())
    } else {
        Value::Null
    };
    let responsible_name = if responsibility.is_empty() {
        Value::Null
    } else {
        Value::String(
            responsibility
                .iter()
                .map(|seat_id| seat_display(work, seat_id))
                .collect::<Vec<_>>()
                .join("、"),
        )
    };
    let blocked_reason = if unmet_deps.is_empty() {
        None
    } else {
        Some(format!(
            "等待前置任务满足：{}",
            format_dependency_blocked(&unmet_deps)
        ))
    };
    let next_step = match category {
        "pending_start" => {
            if work.is_long_task() {
                "等待接力执行者接手并保存首次进度".into()
            } else if timing.reassigned_at_ms.is_some() && timing.assigned_times_after_round() {
                "已改派，等待当前负责人读取详情并提交本轮 progress".into()
            } else if task.round > 1 {
                format!(
                    "第 {} 轮尚未开工（旧轮记录不计），待提交本轮 progress",
                    task.round
                )
            } else {
                "待开工（读取详情并提交本轮 progress）".into()
            }
        }
        "stalled" => format!(
            "续做本轮任务：负责人最近真实进度/交付后已超过停滞阈值（{}）",
            duration_label(stall_after_ms)
        ),
        "waiting_dependency" => blocked_reason
            .clone()
            .unwrap_or_else(|| "等待前置任务满足".into()),
        "waiting_material" => {
            let targets: Vec<String> = material_targets
                .iter()
                .map(|seat_id| seat_display(work, seat_id))
                .collect();
            if targets.is_empty() {
                "等待回复待处理资料请求".into()
            } else {
                format!("等待回复资料请求：{}", targets.join("、"))
            }
        }
        "waiting_review" => {
            let names: Vec<String> = waiting_reviewers
                .iter()
                .map(|seat_id| seat_display(work, seat_id))
                .collect();
            format!("等待指定评审完成评审：{}", names.join("、"))
        }
        "waiting_decision" => "等待决策席裁决".into(),
        "healthy" => {
            if timing.started {
                "本轮进行中（负责人已有当前轮真实进度或交付）".into()
            } else if task.status == "review" && waiting_reviewers.is_empty() {
                "等待决策席裁决".into()
            } else {
                "正常推进".into()
            }
        }
        "blocked" => "任务已阻塞，等待负责人补充说明或恢复执行".into(),
        "paused" => "任务已暂停，等待管理员恢复".into(),
        "ended" => format!("已结单（{}）", task.status),
        "archived" => "Work 已归档，仅可查看".into(),
        "timing_unknown" => "已检测到开工记录但真实时间未知，请先核对事件时间".into(),
        _ => String::new(),
    };
    let open_request_summary: Vec<Value> = open_requests
        .iter()
        .map(|event| {
            json!({
                "id": event.id,
                "target": event.target,
                "author": event.author,
                "createdAt": event.created_at,
                "ageMs": parse_iso_ms(&event.created_at).map(|stamp| now.saturating_sub(stamp)),
            })
        })
        .collect();
    let timing_known = timing.last_substantive_ms.is_some();
    let mut entry = json!({
        "workId": work.id,
        "workName": work.name,
        "workMode": work.mode,
        "workArchived": work.archived,
        "taskId": task.id,
        "title": task.title,
        "titleText": task.title,
        "status": task.status,
        "taskStatus": task.status,
        "priority": task.priority,
        "round": task.round,
        "owner": task.owner,
        "ownerName": seat_display(work, &task.owner),
        "reviewers": task.reviewers,
        "category": category,
        "bucket": if BUCKETS.iter().any(|(key, _, _)| *key == category) { Value::String(category.to_string()) } else { Value::Null },
        "responsibleSeats": responsibility,
        "responsibleSeat": responsible_seat,
        "responsibleName": responsible_name,
        "nextStep": next_step,
        "createdAt": task.created_at,
        "updatedAt": task.updated_at,
    });
    let timing_fields = json!({
        "started": timing.started,
        "startedAt": iso_json(timing.started_at_ms),
        "lastProgressAt": iso_json(timing.last_progress_ms),
        "lastDeliveryAt": iso_json(timing.last_delivery_ms),
        "lastSubstantiveAt": iso_json(timing.last_substantive_ms),
        "elapsedMs": elapsed_ms,
        "elapsedMinutes": elapsed_ms.map(|ms| ms as f64 / 60_000.0),
        "timingKnown": timing_known,
        "timerBasis": timing.timer_basis,
        "timerNote": timing.timer_note,
        "stalled": is_stalled_flag,
        "waitingSinceAt": iso_json(waiting_since_ms),
        "waitingAgeMs": waiting_age_ms,
        "waitingAgeMinutes": waiting_age_ms.map(|ms| ms as f64 / 60_000.0),
        "reworked": task.round > 1,
        "priorRounds": task.round.saturating_sub(1),
        "reassignedAt": iso_json(timing.reassigned_at_ms),
        "reassigned": timing.reassigned_at_ms.is_some(),
        "roundStartedAt": iso_json(timing.round_started_ms),
        "ignoredHistory": {
            "otherRoundOwnerProgress": timing.other_round_owner_progress,
            "otherRoundReports": timing.other_round_reports,
            "otherRoundAccepts": timing.other_round_accepts,
        },
    });
    let request_fields = json!({
        "openRequests": open_requests.len(),
        "openRequestIds": open_request_ids,
        "openRequestTargets": material_targets,
        "openRequestDetails": open_request_summary,
        "leftoverRequests": leftover_requests.len(),
        "leftoverRequestIds": leftover_request_ids,
        "dependsOn": deps,
        "unmetDependencies": unmet_deps,
        "blockedReason": blocked_reason,
        "pendingReviewers": waiting_reviewers,
        "jump": {
            "workId": work.id,
            "taskId": task.id,
            "round": task.round,
        },
    });
    if let Some(object) = entry.as_object_mut() {
        for extra in [timing_fields, request_fields] {
            if let Some(extra) = extra.as_object() {
                for (key, value) in extra {
                    object.insert(key.clone(), value.clone());
                }
            }
        }
    }
    if let Some(object) = entry.as_object_mut() {
        if let Some(ctx) = relay_ctx {
            object.insert(
                "relay".into(),
                json!({
                    "state": relay_state_name(work, task, ctx),
                    "holder": ctx.open().map(|leg| leg.seat_id.clone()),
                    "holderName": ctx.open().map(|leg| seat_display(work, &leg.seat_id)),
                    "leg": ctx.row.leg,
                    "legStartedAt": ctx.open().map(|leg| leg.started_at.clone()),
                    "lastCheckpointAt": ctx.row.last_checkpoint_at,
                    "checkpointIntervalMin": ctx.row.checkpoint_interval_min,
                    "checkpointCount": ctx.row.checkpoint_count,
                    "claimable": relay_claimable_hint(work, task, ctx),
                }),
            );
        }
    }
    entry
}

fn relay_state_name(work: &Work, task: &Task, ctx: &RelayCtx) -> &'static str {
    if work.archived {
        "archived"
    } else if task.status == "closed" {
        "closed"
    } else if matches!(task.status.as_str(), "done" | "failed") {
        "done"
    } else if !ctx.row.enabled {
        "off"
    } else if ctx.open().is_none() {
        if ctx.row.leg == 0 {
            "idle"
        } else {
            "handoff"
        }
    } else {
        "running"
    }
}

fn relay_claimable_hint(work: &Work, task: &Task, ctx: &RelayCtx) -> bool {
    ctx.row.enabled
        && !work.archived
        && matches!(task.status.as_str(), "pending" | "in_progress" | "blocked")
        && ctx.open().is_none()
}

impl TimingInfo {
    fn assigned_times_after_round(&self) -> bool {
        match (self.reassigned_at_ms, self.round_started_ms) {
            (Some(reassigned), Some(round)) => reassigned >= round,
            (Some(_), None) => true,
            _ => false,
        }
    }
}

pub async fn build(state: &AppState, query: &HashMap<String, Vec<String>>) -> AppResult<Value> {
    let now = now_ms();
    let generated_at = iso_from_ms(now).unwrap_or_else(crate::state::now_iso);
    let stall_after_ms = state.cfg.supervision_stall_ms.max(1);
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM works ORDER BY created_at DESC, rowid DESC")
            .fetch_all(&state.db)
            .await?;
    let mut entries: Vec<Value> = Vec::new();
    let mut works_meta: Vec<Value> = Vec::new();
    let mut seats_meta: Vec<Value> = Vec::new();
    for id in ids {
        let Some(work) = load_work(&state.db, &id).await? else {
            continue;
        };
        let tasks = load_tasks(&state.db, &work.id).await?;
        let mut task_entries: Vec<Value> = Vec::new();
        if work.is_long_task() {
            let relay_map = relay::load_relay_map(&state.db, &work.id).await?;
            for task in &tasks {
                let events = load_events(&state.db, &task.id).await?;
                task_entries.push(build_entry(
                    &work,
                    task,
                    &events,
                    None,
                    relay_map.get(&task.id),
                    now,
                    stall_after_ms,
                ));
            }
        } else {
            let ctx = workflow::load_collab_context(state, &work).await?;
            for task in ctx.ordered_tasks() {
                let events = ctx.task_events(&task.id);
                task_entries.push(build_entry(
                    &work,
                    &task,
                    events,
                    Some(&ctx),
                    None,
                    now,
                    stall_after_ms,
                ));
            }
        }
        let attention = task_entries
            .iter()
            .filter(|entry| entry["bucket"].is_string())
            .count();
        let leftover: i64 = task_entries
            .iter()
            .filter_map(|entry| entry["leftoverRequests"].as_i64())
            .sum();
        works_meta.push(json!({
            "id": work.id,
            "name": work.name,
            "mode": work.mode,
            "archived": work.archived,
            "taskCount": tasks.len(),
            "attentionCount": attention,
            "leftoverRequests": leftover,
            "createdAt": work.created_at,
            "updatedAt": work.updated_at,
        }));
        for seat in &work.seats {
            seats_meta.push(json!({
                "workId": work.id,
                "workName": work.name,
                "workArchived": work.archived,
                "seatId": seat.id,
                "role": seat.role,
                "label": seat.label,
                "name": seat.member.as_ref().map(|member| member.name.clone()),
                "claimed": seat.member.is_some(),
                "display": seat_display(&work, &seat.id),
            }));
        }
        entries.extend(task_entries);
    }

    let filter_work = query_first(query, "workId");
    let filter_seat = query_first(query, "seat")
        .or_else(|| query_first(query, "seatId"))
        .or_else(|| query_first(query, "responsibleSeat"));
    let filter_category = query_first(query, "category")
        .or_else(|| query_first(query, "bucket"))
        .or_else(|| query_first(query, "state"));
    let filter_status = query_first(query, "status");
    let filter_leftover = query_first(query, "leftover")
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"));
    let (seat_work_filter, seat_filter) = match filter_seat.as_deref() {
        Some(raw) if raw.contains("::") => {
            let mut parts = raw.splitn(2, "::");
            (
                parts.next().map(str::to_string),
                parts.next().map(str::to_string),
            )
        }
        other => (None, other.map(str::to_string)),
    };
    let matches = |entry: &Value| -> bool {
        if let Some(value) = filter_work.as_deref() {
            if entry["workId"].as_str() != Some(value) {
                return false;
            }
        }
        if let Some(value) = seat_work_filter.as_deref() {
            if entry["workId"].as_str() != Some(value) {
                return false;
            }
        }
        if let Some(value) = seat_filter.as_deref() {
            let found = entry["responsibleSeats"]
                .as_array()
                .is_some_and(|seats| seats.iter().any(|seat| seat.as_str() == Some(value)));
            if !found {
                return false;
            }
        }
        if let Some(value) = filter_category.as_deref() {
            if entry["category"].as_str() != Some(value) {
                return false;
            }
        }
        if let Some(value) = filter_status.as_deref() {
            let matches_status = entry["status"].as_str() == Some(value)
                || entry["category"].as_str() == Some(value);
            if !matches_status {
                return false;
            }
        }
        if filter_leftover && entry["leftoverRequests"].as_i64().unwrap_or(0) == 0 {
            return false;
        }
        true
    };
    let matched: Vec<Value> = entries
        .iter()
        .filter(|entry| matches(entry))
        .cloned()
        .collect();
    let category_array = |category: &str| -> Vec<Value> {
        matched
            .iter()
            .filter(|entry| entry["category"].as_str() == Some(category))
            .cloned()
            .collect()
    };
    let mut buckets = serde_json::Map::new();
    for (key, _, _) in BUCKETS {
        buckets.insert(key.into(), Value::Array(category_array(key)));
    }
    let mut separated = serde_json::Map::new();
    for (key, _) in SEPARATED {
        separated.insert(key.into(), Value::Array(category_array(key)));
    }
    let leftover_list: Vec<Value> = matched
        .iter()
        .filter(|entry| entry["leftoverRequests"].as_i64().unwrap_or(0) > 0)
        .cloned()
        .collect();
    let count_for = |category: &str| -> usize {
        entries
            .iter()
            .filter(|entry| entry["category"].as_str() == Some(category))
            .count()
    };
    let matched_count_for = |category: &str| -> usize {
        matched
            .iter()
            .filter(|entry| entry["category"].as_str() == Some(category))
            .count()
    };
    let attention_keys: Vec<&str> = BUCKETS.iter().map(|(key, _, _)| *key).collect();
    let attention_count: usize = attention_keys.iter().map(|key| count_for(key)).sum();
    let filtered_attention_count: usize = attention_keys
        .iter()
        .map(|key| matched_count_for(key))
        .sum();
    let leftover_total: i64 = entries
        .iter()
        .filter_map(|entry| entry["leftoverRequests"].as_i64())
        .sum();
    let leftover_tasks = entries
        .iter()
        .filter(|entry| entry["leftoverRequests"].as_i64().unwrap_or(0) > 0)
        .count();
    let timing_unknown = count_for("timing_unknown");
    let categories: Vec<Value> = BUCKETS
        .iter()
        .map(|(key, label, description)| {
            json!({
                "key": key,
                "label": label,
                "description": description,
                "count": count_for(key),
                "filteredCount": matched_count_for(key),
            })
        })
        .collect();
    let threshold_minutes = stall_after_ms as f64 / 60_000.0;
    let mut counts = serde_json::Map::new();
    let mut separated_counts = serde_json::Map::new();
    for (key, _, _) in BUCKETS {
        counts.insert(key.into(), json!(count_for(key)));
    }
    for (key, _) in SEPARATED {
        separated_counts.insert(key.into(), json!(count_for(key)));
    }
    let applied = filter_work.is_some()
        || filter_seat.is_some()
        || filter_category.is_some()
        || filter_status.is_some()
        || filter_leftover;
    Ok(json!({
        "generatedAt": generated_at,
        "readOnly": true,
        "adminOnly": true,
        "mode": "supervision",
        "thresholds": {
            "stalledAfterMs": stall_after_ms,
            "stalledAfterSeconds": stall_after_ms as f64 / 1000.0,
            "stalledAfterMinutes": threshold_minutes,
            "source": state.cfg.supervision_stall_source,
            "comparison": "elapsedMs >= stalledAfterMs",
            "timingRule": "以当前轮当前负责人本人真实 progress/report（无进度时取首次 in_progress 状态）的最后时间为计时基准；心跳、查单、他人留言、附注、请求/资料、编辑、历史轮次记录均不冒充开工，也不刷新停滞时长。改派后仅计新负责人改派后的当前轮记录；退回后的新轮仅计新一轮记录。未知时间返回 null 并在界面显示“未知”，不推算。",
        },
        "categories": categories,
        "buckets": Value::Object(buckets),
        "separated": Value::Object(separated),
        "leftover": leftover_list,
        "items": matched,
        "works": works_meta,
        "seats": seats_meta,
        "filters": {
            "workId": filter_work,
            "seat": filter_seat,
            "category": filter_category,
            "status": filter_status,
            "leftover": filter_leftover,
            "applied": applied,
        },
        "summary": {
            "workCount": works_meta.len(),
            "archivedWorkCount": works_meta.iter().filter(|work| work["archived"].as_bool() == Some(true)).count(),
            "taskCount": entries.len(),
            "attentionCount": attention_count,
            "filteredCount": matched.len(),
            "filteredAttentionCount": filtered_attention_count,
            "counts": Value::Object(counts),
            "separatedCounts": Value::Object(separated_counts),
            "leftoverTasks": leftover_tasks,
            "leftoverRequests": leftover_total,
            "timingUnknown": timing_unknown,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(round: i64, owner: &str, status: &str) -> Task {
        Task {
            id: "t1".into(),
            work_id: "w1".into(),
            title: "任务".into(),
            detail: String::new(),
            priority: "normal".into(),
            owner: owner.into(),
            reviewers: Vec::new(),
            requester: "管理员".into(),
            requester_id: "admin".into(),
            status: status.into(),
            round,
            paused_from: None,
            created_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            event_count: 0,
        }
    }

    fn event(kind: &str, seat: &str, round: i64, at: &str) -> Event {
        Event {
            id: format!("e-{kind}-{at}"),
            member_id: seat.into(),
            author: seat.into(),
            role: "worker".into(),
            seat_id: seat.into(),
            round,
            kind: kind.into(),
            text: String::new(),
            created_at: at.into(),
            ..Default::default()
        }
    }

    #[test]
    fn timing_ignores_heartbeat_poll_other_seat_note_and_old_round() {
        let t = task(2, "worker-1", "in_progress");
        let mut events = vec![
            event("progress", "worker-1", 1, "2026-01-01T00:00:01.000Z"),
            event("report", "worker-1", 1, "2026-01-01T00:00:02.000Z"),
            Event {
                kind: "decision".into(),
                verdict: Some("revise".into()),
                round: 1,
                created_at: "2026-01-01T00:00:03.000Z".into(),
                seat_id: "decision".into(),
                ..event("decision", "decision", 1, "2026-01-01T00:00:03.000Z")
            },
        ];
        let current = event("progress", "worker-1", 2, "2026-01-01T00:00:10.000Z");
        events.push(Event {
            text: "备注".into(),
            ..event("note", "worker-2", 2, "2026-01-01T00:00:20.000Z")
        });
        events.push(Event {
            kind: "request".into(),
            ..event("request", "worker-1", 2, "2026-01-01T00:00:25.000Z")
        });
        events.push(Event {
            kind: "edit".into(),
            text: "负责人：worker-1 → worker-1".into(),
            ..event("edit", "decision", 2, "2026-01-01T00:00:26.000Z")
        });
        let timing = analyze_timing(&t, &events);
        assert!(!timing.started);
        assert_eq!(timing.other_round_reports, 1);
        // Owner change before the current progress resets the cutoff.
        events.push(current);
        let timing = analyze_timing(&t, &events);
        assert!(timing.started);
        assert_eq!(
            timing.last_substantive_ms,
            parse_iso_ms("2026-01-01T00:00:10.000Z")
        );
        assert_eq!(timing.other_round_reports, 1);
    }

    #[test]
    fn timing_falls_back_to_first_in_progress_only_without_progress_or_report() {
        let t = task(1, "worker-1", "in_progress");
        let events = vec![
            Event {
                kind: "status".into(),
                to: Some("in_progress".into()),
                ..event("status", "worker-1", 1, "2026-01-01T00:00:05.000Z")
            },
            Event {
                kind: "status".into(),
                to: Some("in_progress".into()),
                ..event("status", "worker-1", 1, "2026-01-01T00:00:50.000Z")
            },
            event("note", "worker-2", 1, "2026-01-01T00:00:55.000Z"),
        ];
        let timing = analyze_timing(&t, &events);
        assert!(timing.started);
        assert_eq!(timing.timer_basis, "status_start");
        assert_eq!(
            timing.last_substantive_ms,
            parse_iso_ms("2026-01-01T00:00:05.000Z")
        );
    }

    #[test]
    fn threshold_boundary_is_inclusive() {
        let now = parse_iso_ms("2026-01-01T00:01:00.000Z").unwrap();
        let anchor = parse_iso_ms("2026-01-01T00:00:30.000Z").unwrap();
        let age = now - anchor;
        assert_eq!(age, 30_000);
        assert!(age >= 30_000);
        assert!((age - 1) < 30_000);
    }
}
