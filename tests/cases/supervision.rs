use super::*;

fn entry_for<'a>(data: &'a Value, work_id: &str, task_id: &str) -> &'a Value {
    data["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["workId"] == work_id && entry["taskId"] == task_id)
        .unwrap_or_else(|| panic!("missing entry {work_id}/{task_id} in {data}"))
}

fn bucket_has(data: &Value, bucket: &str, work_id: &str, task_id: &str) -> bool {
    data["buckets"][bucket]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["workId"] == work_id && entry["taskId"] == task_id)
}

fn separated_has(data: &Value, key: &str, work_id: &str, task_id: &str) -> bool {
    data["separated"][key]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["workId"] == work_id && entry["taskId"] == task_id)
}

async fn create_task(
    f: &Fixture,
    token: &str,
    title: &str,
    owner: &str,
    reviewers: Value,
    deps: Option<Value>,
) -> String {
    let mut body =
        json!({ "title": title, "detail": "合成验证", "owner": owner, "reviewers": reviewers });
    if let Some(deps) = deps {
        body["dependsOn"] = deps;
    }
    f.ok(Method::POST, "/api/agent/tasks", Some(token), Some(body))
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn supervision_admin_readonly_cross_work_drilldown_timing_and_permissions() {
    let f = Fixture::new(&[("SUPERVISION_STALL_MS", "3000")]).await;
    let work_a = f
        .create_work(
            "督办甲",
            json!({ "mode": "collab", "reviewers": 1, "workers": 2, "sources": 1 }),
        )
        .await;
    let wa = work_a["id"].as_str().unwrap().to_string();
    let (decision, _) = f.join(&work_a, "decision", "决策甲").await;
    let (worker1, _) = f.join(&work_a, "worker-1", "执行甲一").await;
    let (worker2, worker2_claim) = f.join(&work_a, "worker-2", "执行甲二").await;
    let (reviewer, _) = f.join(&work_a, "reviewer-1", "评审甲").await;
    let (source, _) = f.join(&work_a, "source-1", "资料甲").await;
    let work_b = f
        .create_work(
            "督办乙",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let wb = work_b["id"].as_str().unwrap().to_string();
    let (dec_b, _) = f.join(&work_b, "decision", "决策乙").await;
    let (w1_b, _) = f.join(&work_b, "worker-1", "执行乙一").await;
    let work_l = f
        .create_work(
            "接力督办",
            json!({ "mode": "long_task", "workers": 1, "reviewers": 0, "sources": 0 }),
        )
        .await;
    let wl = work_l["id"].as_str().unwrap().to_string();
    let lt = work_l["longTaskId"].as_str().unwrap().to_string();

    let pending_start = create_task(&f, &decision, "待开工任务", "worker-1", json!([]), None).await;
    let stalled = create_task(&f, &decision, "久无进度任务", "worker-1", json!([]), None).await;
    let waiting_dep = create_task(
        &f,
        &decision,
        "等前置任务",
        "worker-1",
        json!([]),
        Some(json!([{ "taskId": pending_start, "condition": "report" }])),
    )
    .await;
    let waiting_material =
        create_task(&f, &decision, "等资料任务", "worker-1", json!([]), None).await;
    let waiting_review = create_task(
        &f,
        &decision,
        "待评审任务",
        "worker-1",
        json!(["reviewer-1"]),
        None,
    )
    .await;
    let waiting_decision =
        create_task(&f, &decision, "待裁决任务", "worker-1", json!([]), None).await;
    let healthy = create_task(&f, &decision, "正常推进任务", "worker-1", json!([]), None).await;
    let same_a = create_task(&f, &decision, "同名任务", "worker-1", json!([]), None).await;
    let rework = create_task(&f, &decision, "退回任务", "worker-1", json!([]), None).await;
    let reassigned = create_task(&f, &decision, "改派任务", "worker-1", json!([]), None).await;
    let ended = create_task(&f, &decision, "已结单遗留任务", "worker-1", json!([]), None).await;
    let paused = create_task(&f, &decision, "暂停遗留任务", "worker-1", json!([]), None).await;
    let same_b = create_task(&f, &dec_b, "同名任务", "worker-1", json!([]), None).await;

    // Waiting material: an open request targets the source seat.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": waiting_material, "round": 1, "append": { "type": "request", "text": "请补材料", "target": "source-1" } })),
    )
    .await;

    // Waiting review and decision stages both have current-round report delivery timestamps.
    for id in [&waiting_review, &waiting_decision] {
        f.ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": id, "round": 1, "append": { "type": "progress", "text": "开工" } })),
        )
        .await;
        f.ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": id, "round": 1, "append": { "type": "report", "text": "交付" } })),
        )
        .await;
    }

    // Healthy progress right before first snapshot.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker1),
        Some(json!({ "id": healthy, "round": 1, "append": { "type": "progress", "text": "刚提交的真实进度" } })),
    )
    .await;

    // Ended task with an unanswered request becomes leftover, not waiting material.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": ended, "round": 1, "append": { "type": "request", "text": "结单前请求", "target": "source-1" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker1),
        Some(json!({ "id": ended, "round": 1, "append": { "type": "progress", "text": "处理" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker1),
        Some(json!({ "id": ended, "round": 1, "append": { "type": "report", "text": "完成" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": ended, "round": 1, "append": { "type": "decision", "verdict": "accept", "text": "验收" } })),
    )
    .await;

    // Paused task with an unanswered request is separated, not waiting material.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": paused, "round": 1, "append": { "type": "request", "text": "暂停前请求", "target": "source-1" } })),
    )
    .await;
    f.ok(
        Method::POST,
        &format!("/api/agent/tasks/control?workId={wa}"),
        Some(&f.admin),
        Some(json!({ "id": paused, "action": "pause" })),
    )
    .await;

    // Rework: round 1 report/revise must not count as round 2 start.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker1),
        Some(json!({ "id": rework, "round": 1, "append": { "type": "progress", "text": "首轮" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker1),
        Some(
            json!({ "id": rework, "round": 1, "append": { "type": "report", "text": "首轮报告" } }),
        ),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": rework, "round": 1, "append": { "type": "decision", "verdict": "revise", "text": "退回" } })),
    )
    .await;

    // Reassignment: old owner progress in the same round must not count for the new owner.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker1),
        Some(json!({ "id": reassigned, "round": 1, "append": { "type": "progress", "text": "旧负责人进度" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": reassigned, "owner": "worker-2" })),
    )
    .await;

    // Archive work B.
    let archived = f
        .ok(
            Method::POST,
            &format!("/api/agent/works/update?workId={wb}"),
            Some(&f.admin),
            Some(json!({ "archived": true })),
        )
        .await;
    assert_eq!(archived["work"]["archived"], true);

    // Start the stalled task's own real progress after all other setup.
    let stalled_started = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": stalled, "round": 1, "append": { "type": "progress", "text": "真实进度" } })),
        )
        .await;
    let progress_event_id = stalled_started["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|event| event["type"] == "progress")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let stalled_progress_at = stalled_started["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|event| event["id"] == progress_event_id)
        .unwrap()["createdAt"]
        .as_str()
        .unwrap()
        .to_string();

    // Heartbeats, polls, notes from owner/others, and historical data must not refresh the timer.
    f.agent_get("/api/agent/heartbeat", &worker1).await;
    f.agent_get("/api/agent/next", &worker1).await;
    f.agent_get("/api/agent/tasks", &worker1).await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker1),
        Some(json!({ "id": stalled, "append": { "type": "note", "text": "负责人留言" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker2),
        Some(json!({ "id": stalled, "append": { "type": "note", "text": "他人留言" } })),
    )
    .await;
    f.agent_get("/api/agent/heartbeat", &source).await;
    let _ = reviewer;

    // Non-admin and cross-work access is denied without leaking titles/counts.
    for token in [&worker1, &source, &dec_b] {
        let (status, value) = f
            .request(Method::GET, "/api/agent/supervision", Some(token), None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
        let text = value.to_string();
        for secret in [
            "督办甲",
            "督办乙",
            "待开工任务",
            "同名任务",
            "已结单遗留任务",
        ] {
            assert!(!text.contains(secret), "leaked {secret}: {text}");
        }
    }
    let (status, value) = f
        .request(
            Method::GET,
            &format!("/api/agent/supervision?workId={wb}"),
            Some(&w1_b),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
    assert!(!value.to_string().contains("同名任务"));

    // First snapshot before threshold: every category and separated treatment is explicit.
    let before = f.agent_get("/api/agent/supervision", &f.admin).await;
    assert_eq!(before["readOnly"], true);
    assert_eq!(before["adminOnly"], true);
    assert_eq!(before["thresholds"]["stalledAfterMs"], 3000);
    assert!(before["thresholds"]["source"]
        .as_str()
        .unwrap()
        .contains("SUPERVISION_STALL_MS"));
    assert!(before["thresholds"]["timingRule"]
        .as_str()
        .unwrap()
        .contains("progress"));
    let categories: Vec<&str> = before["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        categories,
        vec![
            "pending_start",
            "stalled",
            "waiting_dependency",
            "waiting_material",
            "waiting_review",
            "waiting_decision"
        ]
    );
    assert!(bucket_has(&before, "pending_start", &wa, &pending_start));
    assert!(bucket_has(&before, "waiting_dependency", &wa, &waiting_dep));
    assert!(bucket_has(
        &before,
        "waiting_material",
        &wa,
        &waiting_material
    ));
    assert!(bucket_has(&before, "waiting_review", &wa, &waiting_review));
    assert!(bucket_has(
        &before,
        "waiting_decision",
        &wa,
        &waiting_decision
    ));
    assert!(separated_has(&before, "healthy", &wa, &healthy));
    assert!(separated_has(&before, "ended", &wa, &ended));
    assert!(separated_has(&before, "paused", &wa, &paused));
    assert!(separated_has(&before, "archived", &wb, &same_b));
    assert!(!bucket_has(&before, "pending_start", &wb, &same_b));
    assert!(!before["buckets"]["stalled"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["taskId"] == stalled));

    let dep = entry_for(&before, &wa, &waiting_dep);
    assert_eq!(dep["responsibleSeats"], json!(["worker-1"]));
    assert_eq!(dep["dependsOn"][0]["satisfied"], false);
    assert!(dep["blockedReason"]
        .as_str()
        .unwrap()
        .contains("待开工任务"));
    assert!(dep["waitingSinceAt"].is_string());

    let mat = entry_for(&before, &wa, &waiting_material);
    assert_eq!(mat["responsibleSeats"], json!(["source-1"]));
    assert_eq!(mat["openRequests"], 1);
    assert_eq!(mat["openRequestTargets"], json!(["source-1"]));
    assert_eq!(mat["leftoverRequests"], 0);
    assert!(mat["waitingSinceAt"].is_string());
    assert_eq!(mat["openRequestDetails"].as_array().unwrap().len(), 1);

    let rev = entry_for(&before, &wa, &waiting_review);
    assert_eq!(rev["responsibleSeats"], json!(["reviewer-1"]));
    assert_eq!(rev["pendingReviewers"], json!(["reviewer-1"]));
    assert!(rev["lastDeliveryAt"].is_string());
    assert_eq!(rev["waitingSinceAt"], rev["lastDeliveryAt"]);

    let dec = entry_for(&before, &wa, &waiting_decision);
    assert_eq!(dec["responsibleSeats"], json!(["decision"]));
    assert!(dec["lastDeliveryAt"].is_string());

    let ended_entry = entry_for(&before, &wa, &ended);
    assert_eq!(ended_entry["category"], "ended");
    assert_eq!(ended_entry["openRequests"], 0);
    assert_eq!(ended_entry["leftoverRequests"], 1);
    assert_eq!(
        ended_entry["leftoverRequestIds"].as_array().unwrap().len(),
        1
    );
    let paused_entry = entry_for(&before, &wa, &paused);
    assert_eq!(paused_entry["category"], "paused");
    assert_eq!(paused_entry["openRequests"], 0);
    assert_eq!(paused_entry["leftoverRequests"], 1);
    assert!(before["leftover"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["taskId"] == ended && entry["leftoverRequests"] == 1));
    assert!(before["leftover"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["taskId"] == paused && entry["leftoverRequests"] == 1));
    assert!(!before["buckets"]["waiting_material"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["taskId"] == ended || entry["taskId"] == paused));

    let rw = entry_for(&before, &wa, &rework);
    assert_eq!(rw["category"], "pending_start");
    assert_eq!(rw["started"], false);
    assert_eq!(rw["reworked"], true);
    assert_eq!(rw["round"], 2);
    assert_eq!(rw["ignoredHistory"]["otherRoundReports"], 1);
    assert!(rw["nextStep"].as_str().unwrap().contains("第 2 轮"));
    let ra = entry_for(&before, &wa, &reassigned);
    assert_eq!(ra["category"], "pending_start");
    assert_eq!(ra["started"], false);
    assert_eq!(ra["reassigned"], true);
    assert_eq!(ra["responsibleSeats"], json!(["worker-2"]));
    assert_eq!(ra["lastSubstantiveAt"], Value::Null);

    let same_entries: Vec<&Value> = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["title"] == "同名任务")
        .collect();
    assert_eq!(same_entries.len(), 2);
    assert!(same_entries.iter().any(|entry| entry["workId"] == wa
        && entry["taskId"] == same_a
        && entry["workName"] == "督办甲"));
    assert!(same_entries.iter().any(|entry| entry["workId"] == wb
        && entry["taskId"] == same_b
        && entry["workName"] == "督办乙"));
    assert!(same_entries
        .iter()
        .all(|entry| entry["jump"]["taskId"].is_string()));
    let archived_meta = before["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["id"] == wb)
        .unwrap();
    assert_eq!(archived_meta["archived"], true);
    assert_eq!(before["summary"]["archivedWorkCount"], 1);

    let long_entry = entry_for(&before, &wl, &lt);
    assert_eq!(long_entry["workMode"], "long_task");
    assert_eq!(long_entry["category"], "pending_start");
    assert_eq!(long_entry["relay"]["state"], "idle");
    assert_eq!(long_entry["relay"]["claimable"], true);

    // Filters: Work, responsible seat, category and original status.
    let filtered_work = f
        .agent_get(&format!("/api/agent/supervision?workId={wb}"), &f.admin)
        .await;
    assert!(filtered_work["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["workId"] == wb));
    assert_eq!(filtered_work["summary"]["filteredCount"], 1);
    assert_eq!(filtered_work["filters"]["applied"], true);
    let filtered_seat = f
        .agent_get("/api/agent/supervision?seat=source-1", &f.admin)
        .await;
    assert!(filtered_seat["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["responsibleSeats"]
            .as_array()
            .unwrap()
            .iter()
            .any(|seat| seat == "source-1")));
    assert!(filtered_seat["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["taskId"] == waiting_material));
    assert!(!filtered_seat["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["taskId"] == ended || entry["taskId"] == paused));
    let filtered_cat = f
        .agent_get("/api/agent/supervision?category=waiting_material", &f.admin)
        .await;
    assert_eq!(filtered_cat["items"].as_array().unwrap().len(), 1);
    assert_eq!(filtered_cat["items"][0]["taskId"], waiting_material);
    let filtered_status = f
        .agent_get("/api/agent/supervision?status=review", &f.admin)
        .await;
    assert_eq!(filtered_status["items"].as_array().unwrap().len(), 1);
    assert_eq!(filtered_status["items"][0]["taskId"], waiting_review);
    let filtered_leftover = f
        .agent_get("/api/agent/supervision?leftover=true", &f.admin)
        .await;
    assert_eq!(filtered_leftover["items"].as_array().unwrap().len(), 2);
    assert!(filtered_leftover["leftover"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["leftoverRequests"] == 1));

    // No mutation by reading supervision or changing nothing.
    let before_events = f
        .agent_get(&format!("/api/agent/tasks?id={stalled}"), &worker1)
        .await["task"]["eventCount"]
        .as_i64()
        .unwrap();
    let _ = f.agent_get("/api/agent/supervision", &f.admin).await;
    let after_events = f
        .agent_get(&format!("/api/agent/tasks?id={stalled}"), &worker1)
        .await["task"]["eventCount"]
        .as_i64()
        .unwrap();
    assert_eq!(before_events, after_events);

    // Wait past threshold; stalled task keeps the original progress timestamp despite heartbeats/polls/notes.
    tokio::time::sleep(Duration::from_millis(3300)).await;
    let after = f.agent_get("/api/agent/supervision", &f.admin).await;
    let stalled_entry = entry_for(&after, &wa, &stalled);
    assert_eq!(stalled_entry["category"], "stalled");
    assert_eq!(stalled_entry["started"], true);
    assert_eq!(stalled_entry["lastSubstantiveAt"], stalled_progress_at);
    assert_eq!(stalled_entry["stalled"], true);
    assert!(stalled_entry["elapsedMs"].as_i64().unwrap() >= 3000);
    assert_eq!(stalled_entry["timerBasis"], "progress");
    assert!(bucket_has(&after, "stalled", &wa, &stalled));
    assert!(bucket_has(&after, "stalled", &wa, &healthy));
    assert!(!separated_has(&after, "healthy", &wa, &healthy));
    assert_eq!(entry_for(&after, &wa, &rework)["category"], "pending_start");
    assert_eq!(
        entry_for(&after, &wa, &reassigned)["category"],
        "pending_start"
    );
    let stalled_filter = f
        .agent_get("/api/agent/supervision?category=stalled", &f.admin)
        .await;
    assert!(stalled_filter["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["category"] == "stalled"));
    assert!(stalled_filter["buckets"]["stalled"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["taskId"] == stalled));

    // Revocation is immediate for the supervision endpoint and does not leak any other Work.
    let member_id = worker2_claim["identity"]["id"].as_str().unwrap();
    let revoked = f
        .ok(
            Method::POST,
            &format!("/api/agent/revoke?workId={wa}"),
            Some(&f.admin),
            Some(json!({ "seatId": "worker-2", "memberId": member_id })),
        )
        .await;
    assert!(revoked.get("work").is_some());
    let (status, revoked_body) = f
        .request(Method::GET, "/api/agent/supervision", Some(&worker2), None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{revoked_body}");
    let text = revoked_body.to_string();
    for secret in ["督办甲", "督办乙", "待开工任务", "同名任务"] {
        assert!(
            !text.contains(secret),
            "revoked token leaked {secret}: {text}"
        );
    }

    // The existing relay/collab task flows remain compatible after the new endpoint.
    let next = f.agent_get("/api/agent/next", &worker1).await;
    assert!(next["tasks"].is_array());
    let works = f.agent_get("/api/agent/works", &f.admin).await;
    assert!(works["works"]
        .as_array()
        .unwrap()
        .iter()
        .any(|work| work["id"] == wl && work["mode"] == "long_task"));
}

#[tokio::test]
async fn supervision_empty_board_and_non_get_methods_are_safe() {
    let f = Fixture::new(&[]).await;
    let data = f.agent_get("/api/agent/supervision", &f.admin).await;
    assert_eq!(data["summary"]["taskCount"], 0);
    assert_eq!(data["summary"]["attentionCount"], 0);
    assert_eq!(data["items"], json!([]));
    for (key, _, _) in [
        ("pending_start", "", ""),
        ("stalled", "", ""),
        ("waiting_dependency", "", ""),
        ("waiting_material", "", ""),
        ("waiting_review", "", ""),
        ("waiting_decision", "", ""),
    ] {
        assert_eq!(data["buckets"][key], json!([]));
    }
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/supervision",
            Some(&f.admin),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}
