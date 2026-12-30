use crate::collab_checklist::{
    ChecklistItem, ChecklistStore, DecisionRecord, EvidenceRecord, ResponseRecord, ReviewComment,
    RoundRecord,
};
use crate::db::{file_json, load_events, load_files};
use crate::error::{AppError, AppResult};
use crate::model::{Event, Task, Work, WorkFile};
use crate::state::AppState;
use crate::workflow;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

const SINGLE_ROUND_NOTE: &str =
    "当前只有单个轮次（或选择了同一轮），没有可对照的上一轮；仅展示原记录。";
const READ_ONLY_NOTE: &str = "只读对照：仅展示原记录与证据可核验性，不产生系统裁决，不修改旧证据。";
const LEGACY_NOTE: &str = "旧任务没有结构化验收清单：仅按轮展示原文，无法可靠关联的条目保持未关联，不根据关键词推断已修复。";
const CHECKLIST_NOTE: &str =
    "仅按清单稳定条目 ID、事件轮次和证据绑定关联；未使用关键词推断修复或结论。";

pub fn parse_round(raw: Option<&str>) -> AppResult<Option<i64>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let round = trimmed
        .parse::<i64>()
        .ok()
        .filter(|value| *value >= 1)
        .ok_or_else(|| AppError::bad_request("轮次参数须为正整数。"))?;
    Ok(Some(round))
}

fn collect_rounds(events: &[Event], store: Option<&ChecklistStore>, task_round: i64) -> Vec<i64> {
    let mut rounds = BTreeSet::new();
    for event in events {
        if event.round >= 1 {
            rounds.insert(event.round);
        }
    }
    if let Some(store) = store {
        for item in &store.items {
            for round in item.rounds.keys() {
                if *round >= 1 {
                    rounds.insert(*round);
                }
            }
        }
    }
    rounds.insert(task_round.max(1));
    rounds.into_iter().collect()
}

fn select_rounds(
    available: &[i64],
    task_round: i64,
    from: Option<i64>,
    to: Option<i64>,
) -> AppResult<(i64, i64)> {
    let current = if available.contains(&task_round) {
        task_round
    } else {
        available.last().copied().unwrap_or(1)
    };
    let (from_round, to_round) = match (from, to) {
        (None, None) => {
            let to_round = current;
            let from_round = available
                .iter()
                .copied()
                .filter(|round| *round < to_round)
                .max()
                .unwrap_or(to_round);
            (from_round, to_round)
        }
        (Some(from), None) => {
            let to = available
                .iter()
                .copied()
                .filter(|round| *round > from)
                .min()
                .unwrap_or(from);
            (from, to)
        }
        (None, Some(to)) => {
            let from = available
                .iter()
                .copied()
                .filter(|round| *round < to)
                .max()
                .unwrap_or(to);
            (from, to)
        }
        (Some(from), Some(to)) => (from, to),
    };
    workflow::check(
        available.contains(&from_round),
        axum::http::StatusCode::BAD_REQUEST,
        &format!(
            "起始轮次不存在：第 {from_round} 轮；可用轮次：{}。",
            available
                .iter()
                .map(|round| round.to_string())
                .collect::<Vec<_>>()
                .join("、")
        ),
    )?;
    workflow::check(
        available.contains(&to_round),
        axum::http::StatusCode::BAD_REQUEST,
        &format!(
            "目标轮次不存在：第 {to_round} 轮；可用轮次：{}。",
            available
                .iter()
                .map(|round| round.to_string())
                .collect::<Vec<_>>()
                .join("、")
        ),
    )?;
    workflow::check(
        from_round <= to_round,
        axum::http::StatusCode::BAD_REQUEST,
        "轮次对照须按先后顺序（fromRound ≤ toRound）。",
    )?;
    Ok((from_round, to_round))
}

fn raw_event(event: &Event, task_id: &str) -> Value {
    json!({
        "id": event.id,
        "eventId": event.id,
        "type": event.kind,
        "author": event.author,
        "role": event.role,
        "seatId": event.seat_id,
        "round": event.round,
        "text": event.text,
        "verdict": event.verdict,
        "from": event.from,
        "to": event.to,
        "target": event.target,
        "replyTo": event.reply_to,
        "createdAt": event.created_at,
        "recordUrl": format!("/api/agent/tasks?id={task_id}"),
        "exists": true,
    })
}

fn event_record(events: &[Event], event_id: &str, task_id: &str) -> Value {
    match events.iter().find(|event| event.id == event_id) {
        Some(event) => raw_event(event, task_id),
        None => json!({
            "id": event_id,
            "eventId": event_id,
            "exists": false,
            "recordUrl": format!("/api/agent/tasks?id={task_id}"),
            "note": "原事件记录未找到。",
        }),
    }
}

fn round_events(events: &[Event], round: i64) -> Vec<&Event> {
    events.iter().filter(|event| event.round == round).collect()
}

fn round_summaries(events: &[Event], rounds: &[i64], task: &Task) -> Vec<Value> {
    rounds
        .iter()
        .map(|round| {
            let list = round_events(events, *round);
            let count = |kind: &str| list.iter().filter(|event| event.kind == kind).count();
            let returned = list.iter().any(|event| {
                event.kind == "decision" && event.verdict.as_deref() == Some("revise")
            });
            json!({
                "round": round,
                "eventCount": list.len(),
                "reportCount": count("report"),
                "reviewCount": count("review"),
                "decisionCount": count("decision"),
                "returned": returned,
                "isCurrent": *round == task.round,
            })
        })
        .collect()
}

fn return_history(events: &[Event], task_id: &str) -> Value {
    let items: Vec<Value> = events
        .iter()
        .filter(|event| event.kind == "decision" && event.verdict.as_deref() == Some("revise"))
        .map(|event| {
            json!({
                "round": event.round,
                "eventId": event.id,
                "author": event.author,
                "at": event.created_at,
                "reason": event.text,
                "verdict": event.verdict,
                "recordUrl": format!("/api/agent/tasks?id={task_id}"),
            })
        })
        .collect();
    let count = items.len();
    json!({
        "count": count,
        "repeated": count >= 2,
        "history": items,
    })
}

fn recall_round(item: &ChecklistItem, round: i64) -> ResolvedRound {
    let Some(outer) = item.rounds.get(&round) else {
        return ResolvedRound {
            outer: None,
            effective: None,
            carried: false,
            carried_from: None,
            source_round: None,
        };
    };
    let carried = outer.carried && outer.status == "passed";
    if !carried {
        return ResolvedRound {
            outer: Some(outer.clone()),
            effective: Some(outer.clone()),
            carried: false,
            carried_from: None,
            source_round: Some(round),
        };
    }
    let mut key = outer.carried_from_round.unwrap_or(round);
    let mut visited = HashSet::new();
    let mut effective = outer.clone();
    let mut source_round = key;
    while visited.insert(key) {
        let Some(candidate) = item.rounds.get(&key) else {
            break;
        };
        effective = candidate.clone();
        source_round = key;
        if candidate.carried && candidate.status == "passed" {
            let next_key = candidate.carried_from_round.unwrap_or(key);
            if next_key == key {
                break;
            }
            key = next_key;
        } else {
            break;
        }
    }
    ResolvedRound {
        outer: Some(outer.clone()),
        effective: Some(effective),
        carried: true,
        carried_from: Some(source_round),
        source_round: Some(source_round),
    }
}

#[derive(Clone, Debug)]
struct ResolvedRound {
    outer: Option<RoundRecord>,
    effective: Option<RoundRecord>,
    carried: bool,
    carried_from: Option<i64>,
    source_round: Option<i64>,
}

#[derive(Clone, Debug)]
struct FileRef {
    item_id: String,
    side: String,
    round: i64,
    event_id: Option<String>,
    server_name: String,
    source_name: Option<String>,
    server_renamed: bool,
    sha256: String,
    bytes: Option<i64>,
    available: bool,
    note: Option<String>,
    download_url: Option<String>,
    expires_at: Option<String>,
    change: Option<String>,
    relation: Option<String>,
    matched: Option<Value>,
    task_id: String,
    files_url: String,
    record_url: String,
}

impl FileRef {
    fn identity(&self) -> String {
        self.source_name
            .clone()
            .unwrap_or_else(|| self.server_name.clone())
    }

    fn name_basis(&self) -> &'static str {
        if self.source_name.is_some() {
            "source_name"
        } else {
            "server_name"
        }
    }

    fn to_json(&self) -> Value {
        let mut value = json!({
            "itemId": self.item_id,
            "side": self.side,
            "round": self.round,
            "role": "file",
            "type": "file",
            "name": self.server_name,
            "serverName": self.server_name,
            "sourceName": self.source_name,
            "sourceKey": self.identity(),
            "nameBasis": self.name_basis(),
            "serverRenamed": self.server_renamed,
            "sha256": self.sha256,
            "bytes": self.bytes,
            "available": self.available,
            "missing": !self.available,
            "reason": if self.available {
                "available"
            } else {
                "file_missing_or_version_changed"
            },
            "note": self.note,
            "taskId": self.task_id,
            "eventId": self.event_id,
            "downloadUrl": self.download_url,
            "expiresAt": self.expires_at,
            "fileListUrl": self.files_url,
            "recordUrl": self.record_url,
        });
        if let Some(object) = value.as_object_mut() {
            if let Some(change) = &self.change {
                object.insert("change".into(), Value::String(change.clone()));
            }
            if let Some(relation) = &self.relation {
                object.insert("relation".into(), Value::String(relation.clone()));
            }
            if let Some(matched) = &self.matched {
                object.insert("matched".into(), matched.clone());
            }
        }
        value
    }
}

fn lookup_file<'a>(
    task: &Task,
    task_files: &'a [WorkFile],
    name: &str,
    sha: &str,
) -> Option<&'a WorkFile> {
    task_files.iter().find(|file| {
        file.name == name
            && file.task_id.as_deref() == Some(task.id.as_str())
            && file.sha256.eq_ignore_ascii_case(sha)
    })
}

#[allow(clippy::too_many_arguments)]
fn file_ref_from_evidence(
    state: &AppState,
    task: &Task,
    task_files: &[WorkFile],
    item_id: &str,
    side: &str,
    response_round: i64,
    response_event_id: &str,
    evidence: &EvidenceRecord,
    files_url: &str,
    record_url: &str,
) -> Option<FileRef> {
    if evidence.kind != "file" {
        return None;
    }
    let server_name = evidence.name.clone().unwrap_or_default();
    let sha256 = evidence.sha256.clone().unwrap_or_default().to_lowercase();
    let matched = lookup_file(task, task_files, &server_name, &sha256);
    let available = matched.is_some();
    let source_name = evidence
        .source_name
        .clone()
        .or_else(|| matched.and_then(|file| file.source_name.clone()));
    let server_renamed = source_name
        .as_deref()
        .is_some_and(|source| source != server_name);
    let (download_url, expires_at) = match matched {
        Some(file) => {
            let view = file_json(state, file, file.uploaded_by.clone());
            (
                view.get("downloadUrl").cloned().unwrap_or(Value::Null),
                view.get("expiresAt").cloned().unwrap_or(Value::Null),
            )
        }
        None => (Value::Null, Value::Null),
    };
    let bytes = matched.map(|file| file.bytes).or(evidence.bytes);
    Some(FileRef {
        item_id: item_id.to_string(),
        side: side.to_string(),
        round: response_round,
        event_id: Some(response_event_id.to_string()),
        server_name,
        source_name,
        server_renamed,
        sha256,
        bytes,
        available,
        note: evidence.note.clone(),
        download_url: download_url.as_str().map(str::to_string),
        expires_at: expires_at.as_str().map(str::to_string),
        change: None,
        relation: None,
        matched: None,
        task_id: task.id.clone(),
        files_url: files_url.to_string(),
        record_url: record_url.to_string(),
    })
}

fn explain_event_evidence(
    evidence: &EvidenceRecord,
    response_round: i64,
    events: &[Event],
    task_id: &str,
) -> Value {
    let event_id = evidence.event_id.clone().unwrap_or_default();
    let expected_round = evidence.event_round.unwrap_or(response_round);
    let found = events.iter().find(|event| event.id == event_id);
    let available = found.is_some_and(|event| {
        event.round == expected_round && (evidence.kind != "report" || event.kind == "report")
    });
    json!({
        "role": evidence.kind,
        "type": evidence.kind,
        "kind": evidence.kind,
        "name": Value::Null,
        "sha256": Value::Null,
        "bytes": Value::Null,
        "taskId": evidence.task_id,
        "eventId": evidence.event_id,
        "eventType": evidence.event_type,
        "eventRound": evidence.event_round,
        "expectedRound": expected_round,
        "eventSeat": evidence.event_seat,
        "selfReport": evidence.self_report,
        "note": evidence.note,
        "available": available,
        "missing": !available,
        "reason": if available {
            "event_available"
        } else {
            "event_missing_or_wrong_round"
        },
        "record": found
            .map(|event| raw_event(event, task_id))
            .unwrap_or(Value::Null),
    })
}

#[allow(clippy::too_many_arguments)]
fn response_snapshot(
    state: &AppState,
    task: &Task,
    task_files: &[WorkFile],
    events: &[Event],
    item_id: &str,
    side: &str,
    comparison_round: i64,
    response: &ResponseRecord,
    files_url: &str,
    record_url: &str,
) -> (Value, Vec<FileRef>) {
    let mut evidence_items = Vec::new();
    let mut refs = Vec::new();
    let mut available_count = 0usize;
    let mut missing_count = 0usize;
    let bound_round = response.round;
    for evidence in &response.evidence {
        if evidence.kind == "file" {
            if let Some(file_ref) = file_ref_from_evidence(
                state,
                task,
                task_files,
                item_id,
                side,
                bound_round,
                &response.event_id,
                evidence,
                files_url,
                record_url,
            ) {
                if file_ref.available {
                    available_count += 1;
                } else {
                    missing_count += 1;
                }
                evidence_items.push(file_ref.to_json());
                refs.push(file_ref);
            }
        } else {
            let value = explain_event_evidence(evidence, bound_round, events, &task.id);
            if value["available"] == true {
                available_count += 1;
            } else {
                missing_count += 1;
            }
            evidence_items.push(value);
        }
    }
    let count = evidence_items.len();
    let evidence_state = if count == 0 {
        "none"
    } else if missing_count > 0 {
        "missing"
    } else {
        "verified"
    };
    let evidence_note = match evidence_state {
        "none" => "未引用证据",
        "missing" => "存在缺失或不可核验的证据",
        _ => "所引证据均可核验",
    };
    let value = json!({
        "text": response.text,
        "eventId": response.event_id,
        "round": response.round,
        "comparisonRound": comparison_round,
        "author": response.author,
        "seatId": response.seat_id,
        "at": response.at,
        "evidence": evidence_items,
        "evidenceSummary": {
            "count": count,
            "availableCount": available_count,
            "missingCount": missing_count,
            "hasEvidence": count > 0,
            "state": evidence_state,
            "note": evidence_note,
        },
    });
    (value, refs)
}

fn return_feedback(record: &RoundRecord, carried: bool) -> Value {
    let decision_rejection = record
        .decision
        .as_ref()
        .filter(|decision| matches!(decision.verdict.as_str(), "revise" | "fail"));
    let status_returned = matches!(record.status.as_str(), "revise" | "failed");
    let review_changes = record
        .review_comments
        .iter()
        .any(|comment| comment.verdict.as_deref() == Some("changes"));
    let returned = !carried && (decision_rejection.is_some() || status_returned);
    let mut reasons = Vec::new();
    if let Some(decision) = decision_rejection {
        reasons.push(json!({
            "source": "decision",
            "verdict": decision.verdict,
            "text": decision.reason,
            "eventId": decision.event_id,
            "author": decision.author,
            "at": decision.at,
        }));
    }
    for comment in &record.review_comments {
        if comment.verdict.as_deref() == Some("changes") {
            reasons.push(json!({
                "source": "review",
                "verdict": comment.verdict,
                "text": comment.comment,
                "eventId": comment.event_id,
                "author": comment.author,
                "at": comment.at,
            }));
        }
    }
    json!({
        "returned": returned,
        "statusReturned": status_returned,
        "decisionRejected": decision_rejection.is_some(),
        "reviewChanges": review_changes,
        "reasons": reasons,
        "note": if returned {
            "上轮存在退回记录；仅展示结构化裁决/评审原因，不按文字关键词推断。"
        } else {
            "上轮无结构化退回记录。"
        },
    })
}

fn comments_snapshot(comments: &[ReviewComment]) -> Vec<Value> {
    comments
        .iter()
        .map(|comment| {
            json!({
                "eventId": comment.event_id,
                "seatId": comment.seat_id,
                "author": comment.author,
                "at": comment.at,
                "verdict": comment.verdict,
                "comment": comment.comment,
            })
        })
        .collect()
}

fn decision_snapshot(decision: &DecisionRecord) -> Value {
    serde_json::to_value(decision).unwrap_or(Value::Null)
}

fn side_event_ids(record: &RoundRecord) -> Vec<String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |id: &str| {
        if !id.is_empty() && seen.insert(id.to_string()) {
            ids.push(id.to_string());
        }
    };
    if let Some(response) = &record.response {
        push(&response.event_id);
    }
    if let Some(decision) = &record.decision {
        push(&decision.event_id);
    }
    for comment in &record.review_comments {
        push(&comment.event_id);
    }
    ids
}

#[allow(clippy::too_many_arguments)]
fn item_side_snapshot(
    state: &AppState,
    task: &Task,
    task_files: &[WorkFile],
    events: &[Event],
    item: &ChecklistItem,
    resolved: &ResolvedRound,
    requested_round: i64,
    side: &str,
    single_absent: bool,
    files_url: &str,
    record_url: &str,
) -> (Value, Vec<FileRef>) {
    if single_absent {
        return (
            json!({
                "round": requested_round,
                "exists": false,
                "singleRound": true,
                "status": "pending",
                "required": false,
                "carried": false,
                "carriedFromRound": null,
                "sourceRound": null,
                "response": null,
                "reviewComments": [],
                "decision": null,
                "returnFeedback": {
                    "returned": false,
                    "statusReturned": false,
                    "decisionRejected": false,
                    "reviewChanges": false,
                    "reasons": [],
                    "note": "单轮任务无上一轮记录。"
                },
                "reportRecord": null,
                "originalRecords": [],
                "note": "单轮任务无上一轮记录。",
            }),
            Vec::new(),
        );
    }
    let Some(record) = resolved.effective.as_ref() else {
        return (
            json!({
                "round": requested_round,
                "exists": false,
                "status": "pending",
                "required": item.active,
                "carried": false,
                "carriedFromRound": null,
                "sourceRound": null,
                "response": null,
                "reviewComments": [],
                "decision": null,
                "returnFeedback": {
                    "returned": false,
                    "statusReturned": false,
                    "decisionRejected": false,
                    "reviewChanges": false,
                    "reasons": [],
                    "note": "该轮尚无该条目记录。"
                },
                "reportRecord": null,
                "originalRecords": [],
                "note": if side == "previous" { "该轮尚无该条目记录。" } else { "该轮尚未提交该条目。" },
            }),
            Vec::new(),
        );
    };
    let (response_value, refs) = match &record.response {
        Some(response) => {
            let (value, refs) = response_snapshot(
                state,
                task,
                task_files,
                events,
                &item.id,
                side,
                requested_round,
                response,
                files_url,
                record_url,
            );
            (Some(value), refs)
        }
        None => (None, Vec::new()),
    };
    let comments = comments_snapshot(&record.review_comments);
    let decision = record.decision.as_ref().map(decision_snapshot);
    let report_record = record
        .response
        .as_ref()
        .map(|response| event_record(events, &response.event_id, &task.id))
        .filter(|value| value["type"] == "report");
    let original_records: Vec<Value> = side_event_ids(record)
        .iter()
        .map(|event_id| event_record(events, event_id, &task.id))
        .collect();
    let outer = resolved.outer.as_ref().unwrap_or(record);
    let carried = resolved.carried;
    let effective_status = if carried {
        "passed"
    } else {
        outer.status.as_str()
    };
    let carried_from = if carried {
        resolved
            .carried_from
            .or(Some(requested_round))
            .map(Value::from)
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let evidence_status = if carried {
        "carried"
    } else if let Some(response) = &response_value {
        response["evidenceSummary"]["state"]
            .as_str()
            .unwrap_or("none")
    } else {
        "not_submitted"
    };
    let (evidence_note, verification_note) = if carried {
        let from = carried_from.as_i64().unwrap_or(requested_round);
        let missing = response_value
            .as_ref()
            .map(|response| {
                response["evidenceSummary"]["missingCount"]
                    .as_u64()
                    .unwrap_or(0)
                    > 0
            })
            .unwrap_or(false);
        (
            if missing {
                "沿用来源证据当前存在缺失或已变更".to_string()
            } else {
                "沿用来源证据保留".to_string()
            },
            format!("沿用第 {from} 轮通过，原证据与裁决来源保留；本轮无需重复验证"),
        )
    } else if let Some(response) = &response_value {
        let summary = &response["evidenceSummary"];
        let count = summary["count"].as_u64().unwrap_or(0);
        let missing = summary["missingCount"].as_u64().unwrap_or(0);
        if count == 0 {
            (
                "未引用证据".to_string(),
                "本轮有回应但未附证据，待核实".to_string(),
            )
        } else if missing > 0 {
            (
                "部分证据缺失或不可核验".to_string(),
                "本轮证据存在缺失或版本变化，待核实".to_string(),
            )
        } else {
            (
                "所引证据均可核验".to_string(),
                "本轮回应证据可核验".to_string(),
            )
        }
    } else {
        (
            "本轮未回应，无有效证据".to_string(),
            "本轮未提交回应，无有效证据".to_string(),
        )
    };
    let decision_note = if decision.is_some() {
        "展示原始决策记录（不产生系统裁决）"
    } else if side == "current" {
        "尚无本轮决策席裁决（不产生系统裁决）"
    } else {
        "该轮无该条目决策记录"
    };
    let value = json!({
        "round": requested_round,
        "exists": true,
        "status": effective_status,
        "recordStatus": record.status,
        "required": outer.required,
        "carried": carried,
        "carriedFromRound": carried_from,
        "sourceRound": resolved.source_round.or(Some(requested_round)),
        "response": response_value,
        "reviewComments": comments,
        "decision": decision,
        "returnFeedback": return_feedback(record, carried),
        "reportRecord": report_record,
        "originalRecords": original_records,
        "evidenceStatus": evidence_status,
        "evidenceNote": evidence_note,
        "verificationNote": verification_note,
        "decisionNote": decision_note,
    });
    (value, refs)
}

fn classify_files(item_id: &str, previous: &mut [FileRef], current: &mut [FileRef]) -> Value {
    for file in current.iter_mut() {
        if !file.available {
            file.change = Some("missing".into());
            file.relation = Some("file_missing_or_version_changed".into());
            continue;
        }
        let identity = file.identity();
        if let Some(matched) = previous
            .iter()
            .find(|candidate| candidate.identity() == identity)
        {
            if matched.sha256.eq_ignore_ascii_case(&file.sha256) {
                file.change = Some("same_content".into());
                file.relation = Some("same_source_same_content".into());
            } else {
                file.change = Some("same_name_changed".into());
                file.relation = Some("same_source_content_changed".into());
            }
            file.matched = Some(matched.to_json());
            continue;
        }
        if let Some(matched) = previous
            .iter()
            .find(|candidate| candidate.sha256.eq_ignore_ascii_case(&file.sha256))
        {
            file.change = Some("same_content".into());
            file.relation = Some("different_name_same_content".into());
            file.matched = Some(matched.to_json());
            continue;
        }
        file.change = Some("new".into());
        file.relation = Some("new_file".into());
    }
    let list = |change: &str| -> Vec<Value> {
        current
            .iter()
            .filter(|file| file.change.as_deref() == Some(change))
            .map(FileRef::to_json)
            .collect()
    };
    let different_name_same_content: Vec<Value> = current
        .iter()
        .filter(|file| file.relation.as_deref() == Some("different_name_same_content"))
        .map(FileRef::to_json)
        .collect();
    let mut missing: Vec<Value> = Vec::new();
    for file in previous.iter() {
        if !file.available {
            missing.push(file.to_json());
        }
    }
    for file in current.iter() {
        if !file.available {
            missing.push(file.to_json());
        }
    }
    let attachment_events = current
        .iter()
        .map(|file| file.event_id.clone().unwrap_or_default())
        .collect::<Vec<_>>();
    json!({
        "itemId": item_id,
        "previous": previous.iter().map(FileRef::to_json).collect::<Vec<_>>(),
        "current": current.iter().map(FileRef::to_json).collect::<Vec<_>>(),
        "new": list("new"),
        "sameContent": list("same_content"),
        "sameNameChanged": list("same_name_changed"),
        "differentNameSameContent": different_name_same_content,
        "missing": missing,
        "currentEventIds": attachment_events,
    })
}

fn item_attachments_missing_extra(
    current_response: &Value,
    attachments: &Value,
    carried: bool,
    active: bool,
) -> (Vec<Value>, bool, String) {
    let mut missing_extra = Vec::new();
    let has_response = current_response.is_object();
    let summary = current_response.get("evidenceSummary");
    let evidence_count = summary
        .and_then(|value| value["count"].as_u64())
        .unwrap_or(0);
    let missing_count = summary
        .and_then(|value| value["missingCount"].as_u64())
        .unwrap_or(0);
    if let Some(evidence) = current_response.get("evidence").and_then(Value::as_array) {
        for entry in evidence {
            if entry["type"] != "file" && entry["missing"] == true {
                missing_extra.push(entry.clone());
            }
        }
    }
    let file_missing = attachments["missing"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["side"] == "current"));
    let evidence_missing = active
        && !carried
        && (!has_response || evidence_count == 0 || missing_count > 0 || file_missing);
    let reason = if !evidence_missing {
        String::new()
    } else if !has_response {
        "本轮未回应，无有效证据".into()
    } else if evidence_count == 0 {
        "本轮回应未附证据".into()
    } else {
        "证据文件或事件缺失、换版或不可核验".into()
    };
    (missing_extra, evidence_missing, reason)
}

#[allow(clippy::too_many_arguments)]
fn item_comparison(
    state: &AppState,
    task: &Task,
    task_files: &[WorkFile],
    events: &[Event],
    item: &ChecklistItem,
    from_round: i64,
    to_round: i64,
    single_round: bool,
    files_url: &str,
    record_url: &str,
) -> Value {
    let previous_resolved = if single_round {
        ResolvedRound {
            outer: None,
            effective: None,
            carried: false,
            carried_from: None,
            source_round: None,
        }
    } else {
        recall_round(item, from_round)
    };
    let target_resolved = recall_round(item, to_round);
    let (previous, previous_refs) = item_side_snapshot(
        state,
        task,
        task_files,
        events,
        item,
        &previous_resolved,
        from_round,
        "previous",
        single_round,
        files_url,
        record_url,
    );
    let (current, current_refs) = item_side_snapshot(
        state,
        task,
        task_files,
        events,
        item,
        &target_resolved,
        to_round,
        "current",
        false,
        files_url,
        record_url,
    );
    let mut previous_refs = previous_refs;
    let mut current_refs = current_refs;
    let mut attachments = classify_files(&item.id, &mut previous_refs, &mut current_refs);
    let carried = target_resolved.carried;
    let response_value = current.get("response").cloned().unwrap_or(Value::Null);
    let has_response = response_value.is_object();
    let response_text_ok = response_value["text"]
        .as_str()
        .is_some_and(|text| !text.trim().is_empty());
    let response_valid = response_value["evidenceSummary"]["state"].as_str() == Some("verified");
    let response_evidence_count = response_value["evidenceSummary"]["count"]
        .as_u64()
        .unwrap_or(0);
    let (missing_extra, evidence_missing, missing_reason) =
        item_attachments_missing_extra(&response_value, &attachments, carried, item.active);
    if !missing_extra.is_empty() {
        if let Some(missing) = attachments.get_mut("missing").and_then(Value::as_array_mut) {
            missing.extend(missing_extra.clone());
        }
    }
    let combined_missing: Vec<Value> = attachments["missing"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(object) = attachments.as_object_mut() {
        object.insert("evidenceMissing".into(), Value::Bool(evidence_missing));
        object.insert(
            "missingReason".into(),
            Value::String(missing_reason.clone()),
        );
        object.insert("allMissingEvidence".into(), Value::Array(combined_missing));
    }
    let previous_returned = previous["returnFeedback"]["returned"] == true;
    let status = if !item.active {
        "cancelled"
    } else if carried {
        "carried_passed"
    } else if has_response {
        if response_text_ok && response_valid && response_evidence_count > 0 {
            "responded"
        } else {
            "needs_verification"
        }
    } else {
        "unresponded"
    };
    let status_label = match status {
        "responded" => "已回应",
        "unresponded" => "未回应",
        "carried_passed" => "沿用通过",
        "needs_verification" => "待核实",
        "cancelled" => "已取消",
        _ => "待核实",
    };
    let status_reason = match status {
        "responded" => "本轮有回应，且引用证据可核验。".to_string(),
        "unresponded" => {
            if previous_returned {
                "上轮存在退回记录，但本轮未提交该条目回应。".into()
            } else if single_round {
                "本轮（唯一轮次）未提交该条目回应。".into()
            } else {
                "本轮未提交该条目回应。".into()
            }
        }
        "carried_passed" => format!(
            "沿用第 {} 轮通过，原回应、证据与裁决来源保留。",
            target_resolved
                .carried_from
                .or(target_resolved.source_round)
                .unwrap_or(to_round)
        ),
        "needs_verification" => {
            if !missing_reason.is_empty() {
                format!("{missing_reason}，待核实。")
            } else if !response_text_ok {
                "响应记录文本为空或不完整，待核实。".into()
            } else {
                "证据不足或无法可靠核验，待核实。".into()
            }
        }
        "cancelled" => format!(
            "条目已取消{}，不产生系统裁决。",
            item.cancel_reason
                .as_deref()
                .filter(|reason| !reason.trim().is_empty())
                .map(|reason| format!("（{reason}）"))
                .unwrap_or_default()
        ),
        _ => "待核实。".into(),
    };
    let evidence_status = current["evidenceStatus"]
        .as_str()
        .unwrap_or("not_submitted");
    let verification_note = current["verificationNote"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let decision_note = current["decisionNote"].as_str().unwrap_or("").to_string();
    let original_report = current.get("reportRecord").cloned().unwrap_or(Value::Null);
    let mut original_records: Vec<Value> = Vec::new();
    let mut seen_events = HashSet::new();
    for side in [&previous, &current] {
        for record in side["originalRecords"].as_array().into_iter().flatten() {
            let id = record["eventId"].as_str().unwrap_or("");
            if !id.is_empty() && seen_events.insert(id.to_string()) {
                original_records.push(record.clone());
            }
        }
    }
    let attachments_summary = attachments["missing"].as_array().map(Vec::len).unwrap_or(0);
    json!({
        "id": item.id,
        "title": item.title,
        "criterion": item.criterion,
        "acceptance": item.criterion,
        "active": item.active,
        "cancelled": !item.active,
        "cancelReason": item.cancel_reason,
        "standardVersion": item.standard_version.max(1),
        "comparisonStatus": status,
        "status": status,
        "statusLabel": status_label,
        "statusReason": status_reason,
        "previousReturned": previous_returned,
        "carried": carried,
        "carriedFromRound": target_resolved.carried_from,
        "previous": previous,
        "current": current,
        "attachments": attachments,
        "evidence": attachments,
        "evidenceMissing": evidence_missing,
        "missingEvidenceCount": attachments_summary,
        "verification": {
            "evidenceStatus": evidence_status,
            "verificationNote": verification_note,
            "decision": current["decision"],
            "reviewComments": current["reviewComments"],
            "decisionNote": decision_note,
            "systemDecision": null,
            "note": "仅展示原记录、证据可核验性与对照状态，不产生系统裁决。",
        },
        "originalReport": original_report,
        "originalRecords": original_records,
        "trace": {
            "itemId": item.id,
            "standardVersion": item.standard_version.max(1),
            "fromRound": from_round,
            "toRound": to_round,
            "previousEventIds": previous["originalRecords"].as_array().into_iter().flatten().filter_map(|record| record["eventId"].as_str().map(str::to_string)).collect::<Vec<_>>(),
            "currentEventIds": current["originalRecords"].as_array().into_iter().flatten().filter_map(|record| record["eventId"].as_str().map(str::to_string)).collect::<Vec<_>>(),
            "status": status,
            "statusBasis": status_reason,
        },
    })
}

fn unique_count(items: &[Value]) -> usize {
    let mut keys = HashSet::new();
    for item in items {
        keys.insert(format!(
            "{}|{}",
            item["name"].as_str().unwrap_or(""),
            item["sha256"].as_str().unwrap_or("")
        ));
    }
    keys.len()
}

fn file_evidence_links(store: Option<&ChecklistStore>) -> HashMap<String, Vec<Value>> {
    let mut map: HashMap<String, Vec<Value>> = HashMap::new();
    let Some(store) = store else {
        return map;
    };
    for item in &store.items {
        for (round, record) in &item.rounds {
            let Some(response) = &record.response else {
                continue;
            };
            for evidence in &response.evidence {
                if evidence.kind != "file" {
                    continue;
                }
                let name = evidence.name.clone().unwrap_or_default();
                map.entry(name).or_default().push(json!({
                    "itemId": item.id,
                    "round": round,
                    "eventId": response.event_id,
                    "sha256": evidence.sha256,
                }));
            }
        }
    }
    map
}

fn task_files_view(
    state: &AppState,
    task_files: &[WorkFile],
    store: Option<&ChecklistStore>,
    files_url: &str,
) -> Vec<Value> {
    let links = file_evidence_links(store);
    task_files
        .iter()
        .map(|file| {
            let mut view = file_json(state, file, file.uploaded_by.clone());
            if let Some(object) = view.as_object_mut() {
                let file_links = links.get(&file.name).cloned().unwrap_or_default();
                let rounds: Vec<i64> = {
                    let mut set = BTreeSet::new();
                    for link in &file_links {
                        if let Some(round) = link["round"].as_i64() {
                            set.insert(round);
                        }
                    }
                    set.into_iter().collect()
                };
                object.insert("evidenceLinks".into(), Value::Array(file_links.clone()));
                object.insert("roundLinked".into(), Value::Bool(!file_links.is_empty()));
                object.insert(
                    "linkedRounds".into(),
                    Value::Array(rounds.into_iter().map(Value::from).collect()),
                );
                object.insert("fileListUrl".into(), Value::String(files_url.to_string()));
                object.insert(
                    "roundAssociation".into(),
                    Value::String(if file_links.is_empty() {
                        "unlinked".into()
                    } else {
                        "evidence_binding".into()
                    }),
                );
            }
            view
        })
        .collect()
}

pub async fn compare(
    state: &AppState,
    work: &Work,
    task: &Task,
    from_param: Option<i64>,
    to_param: Option<i64>,
) -> AppResult<Value> {
    if work.is_long_task() {
        return Err(AppError::conflict(
            "普通任务轮次对照仅适用于普通协作任务；接力任务请使用 /api/agent/next 查看清单与接力记录。",
        ));
    }
    let events = load_events(&state.db, &task.id).await?;
    let all_files = load_files(&state.db, &work.id).await?;
    let task_files: Vec<WorkFile> = all_files
        .into_iter()
        .filter(|file| file.task_id.as_deref() == Some(task.id.as_str()))
        .collect();
    let store = crate::collab_checklist::load(&state.db, &task.id).await?;
    let available = collect_rounds(&events, store.as_ref(), task.round);
    let (from_round, to_round) = select_rounds(&available, task.round, from_param, to_param)?;
    let single_round = from_round == to_round;
    let from_index = available.iter().position(|round| *round == from_round);
    let to_index = available.iter().position(|round| *round == to_round);
    let adjacent =
        !single_round && matches!((from_index, to_index), (Some(from), Some(to)) if to == from + 1);
    let to_is_current = to_round == task.round;
    let historical_view = to_round < task.round;
    let historical = !single_round && (!adjacent || historical_view);
    let task_url = format!("/api/agent/tasks?id={}", task.id);
    let files_url = format!("/api/agent/files?taskId={}", task.id);

    let returns = return_history(&events, &task.id);
    let repeated_returns = returns["repeated"] == true;
    let return_count = returns["count"].as_u64().unwrap_or(0);

    let mut item_values: Vec<Value> = Vec::new();
    if let Some(store) = &store {
        for item in &store.items {
            let existed_by_to = item.rounds.keys().any(|round| *round <= to_round)
                || item.rounds.contains_key(&from_round)
                || item.rounds.contains_key(&to_round);
            if !existed_by_to {
                continue;
            }
            item_values.push(item_comparison(
                state,
                task,
                &task_files,
                &events,
                item,
                from_round,
                to_round,
                single_round,
                &files_url,
                &task_url,
            ));
        }
    }

    let mut agg_new: Vec<Value> = Vec::new();
    let mut agg_same_content: Vec<Value> = Vec::new();
    let mut agg_same_name_changed: Vec<Value> = Vec::new();
    let mut agg_different_name_same_content: Vec<Value> = Vec::new();
    let mut agg_missing: Vec<Value> = Vec::new();
    let mut missing_evidence_items: Vec<Value> = Vec::new();
    let mut previous_file_count = 0usize;
    let mut current_file_count = 0usize;
    let mut all_refs: Vec<Value> = Vec::new();
    for item in &item_values {
        let attachments = &item["attachments"];
        for (key, target) in [
            ("new", &mut agg_new),
            ("sameContent", &mut agg_same_content),
            ("sameNameChanged", &mut agg_same_name_changed),
            (
                "differentNameSameContent",
                &mut agg_different_name_same_content,
            ),
            ("missing", &mut agg_missing),
        ] {
            if let Some(list) = attachments[key].as_array() {
                target.extend(list.iter().cloned());
            }
        }
        if let Some(list) = attachments["previous"].as_array() {
            previous_file_count += list.len();
            all_refs.extend(list.iter().cloned());
        }
        if let Some(list) = attachments["current"].as_array() {
            current_file_count += list.len();
            all_refs.extend(list.iter().cloned());
        }
        if attachments["evidenceMissing"] == true {
            missing_evidence_items.push(json!({
                "itemId": item["id"],
                "status": item["comparisonStatus"],
                "reason": attachments["missingReason"],
            }));
        }
    }
    let referenced_file_count = unique_count(&all_refs);
    let no_attachments = referenced_file_count == 0;
    let no_task_files = task_files.is_empty();
    let attachment_state = if !agg_missing.is_empty() || !missing_evidence_items.is_empty() {
        "missing"
    } else if referenced_file_count == 0 {
        "none"
    } else if !agg_new.is_empty()
        || !agg_same_name_changed.is_empty()
        || !agg_different_name_same_content.is_empty()
    {
        "changed"
    } else {
        "same_content"
    };
    let attachment_note = if attachment_state == "none" {
        if no_task_files {
            "本任务与所选轮次均无附件。".to_string()
        } else {
            format!(
                "所选轮次没有已绑定的附件证据；本任务有 {} 个任务附件，但未按时间或名称后缀推断轮次归属，仅在附件列表提供入口。",
                task_files.len()
            )
        }
    } else if attachment_state == "missing" {
        "存在证据缺失、换版或未提交有效证据，详见下方缺失列表与条目。".into()
    } else if attachment_state == "changed" {
        "所选轮次附件存在新增、同源内容变化或不同名相同内容。".into()
    } else {
        "所选轮次附件内容与来源一致。".into()
    };
    let attachments_top = json!({
        "state": attachment_state,
        "hasAttachments": !no_attachments,
        "noAttachments": no_attachments,
        "noTaskFiles": no_task_files,
        "taskFileCount": task_files.len(),
        "referencedFileCount": referenced_file_count,
        "previousCount": previous_file_count,
        "currentCount": current_file_count,
        "new": agg_new,
        "sameContent": agg_same_content,
        "sameNameChanged": agg_same_name_changed,
        "differentNameSameContent": agg_different_name_same_content,
        "missing": agg_missing,
        "missingEvidenceItems": missing_evidence_items,
        "note": attachment_note,
        "sourceAssociationNote": "服务端名称冲突改名时按上传时记录的 sourceName 与证据绑定的 SHA-256 关联；不按时间或剥离名称尾号硬配。",
    });

    let raw_from: Vec<Value> = round_events(&events, from_round)
        .into_iter()
        .map(|event| raw_event(event, &task.id))
        .collect();
    let raw_to: Vec<Value> = round_events(&events, to_round)
        .into_iter()
        .map(|event| raw_event(event, &task.id))
        .collect();
    let mut original_records: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();
    for event in round_events(&events, from_round)
        .into_iter()
        .chain(round_events(&events, to_round))
    {
        if seen.insert(event.id.clone()) {
            original_records.push(raw_event(event, &task.id));
        }
    }

    let legacy_unstructured = store.is_none();
    let structure = json!({
        "kind": if legacy_unstructured { "legacy_unstructured" } else { "checklist" },
        "linked": !legacy_unstructured,
        "unlinked": legacy_unstructured,
        "itemCount": item_values.len(),
        "note": if legacy_unstructured { LEGACY_NOTE } else { CHECKLIST_NOTE },
    });

    let mut notices: Vec<String> = vec![READ_ONLY_NOTE.to_string()];
    if single_round {
        notices.push(SINGLE_ROUND_NOTE.to_string());
    }
    if historical {
        notices.push(format!(
            "正在查看历史或非相邻轮次对照（第 {from_round} 轮 → 第 {to_round} 轮，当前第 {} 轮），仅只读展示。",
            task.round
        ));
    }
    if work.archived {
        notices.push("Work 已归档，仅可查看轮次对照，不能修改旧证据。".into());
    }
    if legacy_unstructured {
        notices.push(LEGACY_NOTE.to_string());
    }
    if no_attachments {
        notices.push(attachment_note.clone());
    }
    if repeated_returns {
        notices.push(format!(
            "任务出现重复退回（共 {return_count} 次退回）；以下仅对照所选轮次记录，不产生系统裁决。"
        ));
    }

    let state_json = json!({
        "singleRound": single_round,
        "fromRound": from_round,
        "toRound": to_round,
        "adjacent": adjacent,
        "historical": historical,
        "historicalView": historical_view,
        "toIsCurrent": to_is_current,
        "noAttachments": no_attachments,
        "noTaskFiles": no_task_files,
        "repeatedReturns": repeated_returns,
        "returnCount": return_count,
        "archived": work.archived,
        "legacyUnstructured": legacy_unstructured,
        "unlinked": legacy_unstructured,
        "readOnly": true,
        "notices": notices,
    });

    let rounds_summary = round_summaries(&events, &available, task);
    let task_files_json = task_files_view(state, &task_files, store.as_ref(), &files_url);

    Ok(json!({
        "taskId": task.id,
        "workId": work.id,
        "taskTitle": task.title,
        "taskStatus": task.status,
        "taskRound": task.round,
        "workArchived": work.archived,
        "readOnly": true,
        "doesNotProduceDecision": true,
        "systemDecision": null,
        "doesNotModifyEvidence": true,
        "state": state_json,
        "structure": structure,
        "unlinked": legacy_unstructured,
        "fromRound": from_round,
        "toRound": to_round,
        "availableRounds": rounds_summary,
        "returns": returns,
        "attachments": attachments_top,
        "attachmentsSummary": {
            "state": attachments_top["state"],
            "hasAttachments": attachments_top["hasAttachments"],
            "new": attachments_top["new"].as_array().map(Vec::len).unwrap_or(0),
            "sameContent": attachments_top["sameContent"].as_array().map(Vec::len).unwrap_or(0),
            "sameNameChanged": attachments_top["sameNameChanged"].as_array().map(Vec::len).unwrap_or(0),
            "differentNameSameContent": attachments_top["differentNameSameContent"].as_array().map(Vec::len).unwrap_or(0),
            "missing": attachments_top["missing"].as_array().map(Vec::len).unwrap_or(0),
        },
        "items": item_values,
        "rawRounds": {
            "previous": {
                "round": from_round,
                "singleRound": single_round,
                "events": raw_from,
            },
            "current": {
                "round": to_round,
                "events": raw_to,
            },
        },
        "originalRecords": original_records,
        "files": task_files_json,
        "links": {
            "task": task_url,
            "files": files_url,
            "downloadAuth": "existing-signed-download-url",
            "note": "附件入口仅列出当前任务绑定的文件；下载沿用现有签名下载校验，不扩大可见范围。",
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, round: i64, kind: &str, verdict: Option<&str>, text: &str) -> Event {
        Event {
            id: id.into(),
            member_id: id.into(),
            author: "甲".into(),
            role: "worker".into(),
            seat_id: "worker-1".into(),
            round,
            kind: kind.into(),
            text: text.into(),
            verdict: verdict.map(str::to_string),
            from: None,
            to: None,
            target: None,
            reply_to: None,
            meta: None,
            created_at: "2026-01-01T00:00:00.000Z".into(),
        }
    }

    fn item_with(rounds: Vec<(i64, RoundRecord)>) -> ChecklistItem {
        ChecklistItem {
            id: "I1".into(),
            title: "条目".into(),
            criterion: "标准".into(),
            active: true,
            standard_version: 1,
            standard_changed_at: None,
            standard_changed_by: None,
            standard_change_reason: None,
            cancelled_at: None,
            cancelled_by: None,
            cancel_reason: None,
            created_at: None,
            updated_at: None,
            rounds: rounds.into_iter().collect(),
            superseded: Vec::new(),
        }
    }

    fn pending(round: i64) -> RoundRecord {
        RoundRecord {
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

    #[test]
    fn round_selection_defaults_to_adjacent_current_and_allows_history() {
        let available = vec![1, 2, 3];
        assert_eq!(select_rounds(&available, 3, None, None).unwrap(), (2, 3));
        assert_eq!(
            select_rounds(&available, 3, Some(1), Some(3)).unwrap(),
            (1, 3)
        );
        assert_eq!(select_rounds(&[1], 1, None, None).unwrap(), (1, 1));
        assert_eq!(select_rounds(&available, 3, Some(1), None).unwrap(), (1, 2));
        assert!(select_rounds(&available, 3, Some(3), Some(2)).is_err());
        assert!(select_rounds(&available, 3, Some(9), None).is_err());
    }

    #[test]
    fn file_classification_uses_recorded_source_name_and_content_only() {
        let mut previous = vec![FileRef {
            item_id: "I1".into(),
            side: "previous".into(),
            round: 2,
            event_id: Some("r2".into()),
            server_name: "report.txt".into(),
            source_name: Some("report.txt".into()),
            server_renamed: false,
            sha256: "a".repeat(64),
            bytes: Some(1),
            available: true,
            note: None,
            download_url: None,
            expires_at: None,
            change: None,
            relation: None,
            matched: None,
            task_id: "t".into(),
            files_url: "/files".into(),
            record_url: "/task".into(),
        }];
        let mut current = vec![
            FileRef {
                item_id: "I1".into(),
                side: "current".into(),
                round: 3,
                event_id: Some("r3".into()),
                server_name: "report (2).txt".into(),
                source_name: Some("report.txt".into()),
                server_renamed: true,
                sha256: "b".repeat(64),
                bytes: Some(2),
                available: true,
                note: None,
                download_url: None,
                expires_at: None,
                change: None,
                relation: None,
                matched: None,
                task_id: "t".into(),
                files_url: "/files".into(),
                record_url: "/task".into(),
            },
            FileRef {
                item_id: "I1".into(),
                side: "current".into(),
                round: 3,
                event_id: Some("r3".into()),
                server_name: "copy.txt".into(),
                source_name: Some("copy.txt".into()),
                server_renamed: false,
                sha256: "a".repeat(64),
                bytes: Some(1),
                available: true,
                note: None,
                download_url: None,
                expires_at: None,
                change: None,
                relation: None,
                matched: None,
                task_id: "t".into(),
                files_url: "/files".into(),
                record_url: "/task".into(),
            },
        ];
        let result = classify_files("I1", &mut previous, &mut current);
        assert_eq!(result["sameNameChanged"].as_array().unwrap().len(), 1);
        assert_eq!(result["sameNameChanged"][0]["change"], "same_name_changed");
        assert_eq!(
            result["differentNameSameContent"].as_array().unwrap().len(),
            1
        );
        assert_eq!(
            result["differentNameSameContent"][0]["relation"],
            "different_name_same_content"
        );
        assert!(previous[0].change.is_none());
    }

    #[test]
    fn legacy_server_renamed_name_is_not_matched_by_stripping_suffix() {
        let mut previous = vec![FileRef {
            item_id: "I1".into(),
            side: "previous".into(),
            round: 1,
            event_id: None,
            server_name: "report.txt".into(),
            source_name: None,
            server_renamed: false,
            sha256: "a".repeat(64),
            bytes: None,
            available: true,
            note: None,
            download_url: None,
            expires_at: None,
            change: None,
            relation: None,
            matched: None,
            task_id: "t".into(),
            files_url: "/files".into(),
            record_url: "/task".into(),
        }];
        let mut current = vec![FileRef {
            item_id: "I1".into(),
            side: "current".into(),
            round: 2,
            event_id: None,
            server_name: "report (2).txt".into(),
            source_name: None,
            server_renamed: false,
            sha256: "b".repeat(64),
            bytes: None,
            available: true,
            note: None,
            download_url: None,
            expires_at: None,
            change: None,
            relation: None,
            matched: None,
            task_id: "t".into(),
            files_url: "/files".into(),
            record_url: "/task".into(),
        }];
        let result = classify_files("I1", &mut previous, &mut current);
        assert_eq!(result["new"].as_array().unwrap().len(), 1);
        assert!(result["sameNameChanged"].as_array().unwrap().is_empty());
    }

    #[test]
    fn carried_round_resolves_original_source_and_return_feedback() {
        let mut round1 = pending(1);
        round1.status = "passed".into();
        round1.decision = Some(DecisionRecord {
            verdict: "pass".into(),
            reason: "通过".into(),
            event_id: "d1".into(),
            seat_id: "decision".into(),
            author: "决策".into(),
            at: "2026-01-01T00:00:00.000Z".into(),
            round: 1,
            standard_version: 1,
            criterion: "标准".into(),
        });
        let mut round2 = pending(2);
        round2.status = "passed".into();
        round2.carried = true;
        round2.required = false;
        round2.carried_from_round = Some(1);
        let item = item_with(vec![(1, round1.clone()), (2, round2)]);
        let resolved = recall_round(&item, 2);
        assert!(resolved.carried);
        assert_eq!(resolved.source_round, Some(1));
        assert_eq!(resolved.carried_from, Some(1));
        assert_eq!(
            resolved.effective.unwrap().decision.unwrap().verdict,
            "pass"
        );
        let mut revise = pending(1);
        revise.status = "revise".into();
        revise.decision = Some(DecisionRecord {
            verdict: "revise".into(),
            reason: "补充".into(),
            event_id: "d2".into(),
            seat_id: "decision".into(),
            author: "决策".into(),
            at: "2026-01-01T00:00:00.000Z".into(),
            round: 1,
            standard_version: 1,
            criterion: "标准".into(),
        });
        let feedback = return_feedback(&revise, false);
        assert_eq!(feedback["returned"], true);
        assert_eq!(feedback["reasons"][0]["text"], "补充");
    }

    #[test]
    fn return_history_marks_repeated_revisions() {
        let events = vec![
            event("e1", 1, "decision", Some("revise"), "退回一"),
            event("e2", 2, "decision", Some("revise"), "退回二"),
            event("e3", 3, "report", None, "完成"),
        ];
        let returns = return_history(&events, "task");
        assert_eq!(returns["count"], 2);
        assert_eq!(returns["repeated"], true);
        let raw = raw_event(&events[0], "task");
        assert_eq!(raw["round"], 1);
    }
}
