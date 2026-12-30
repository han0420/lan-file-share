use super::*;

async fn presence_of(f: &Fixture, work_id: &str, seat_id: &str) -> Value {
    let works = f.agent_get("/api/agent/works", &f.admin).await;
    works["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["id"] == work_id)
        .unwrap()["seats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|seat| seat["id"] == seat_id)
        .unwrap()["member"]["presence"]
        .clone()
}

fn find_task<'a>(view: &'a Value, id: &str) -> &'a Value {
    view["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == id)
        .unwrap_or_else(|| panic!("task {id} missing in {view}"))
}

#[tokio::test]
async fn heartbeat_and_real_task_polling_are_distinguished() {
    let f = Fixture::new(&[("PRESENCE_TTL_MS", "5000")]).await;
    let work = f
        .create_work(
            "在线与查单",
            json!({ "mode": "collab", "reviewers": 0, "workers": 2, "sources": 0 }),
        )
        .await;
    let work_id = work["id"].as_str().unwrap().to_string();
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let initial = presence_of(&f, &work_id, "worker-1").await;
    assert_eq!(initial["online"], false);
    assert!(initial["lastSeenAt"].is_null());
    assert!(initial["lastPollAt"].is_null());

    // Any authenticated request refreshes online/lastSeenAt only; /me is not a task poll.
    let _ = f.agent_get("/api/agent/me", &worker).await;
    let after_me = presence_of(&f, &work_id, "worker-1").await;
    assert_eq!(after_me["online"], true);
    assert!(after_me["lastSeenAt"].is_string());
    assert!(after_me["lastPollAt"].is_null());

    tokio::time::sleep(Duration::from_millis(15)).await;
    let _ = f.agent_get("/api/agent/heartbeat", &worker).await;
    let after_heartbeat = presence_of(&f, &work_id, "worker-1").await;
    assert_ne!(after_heartbeat["lastSeenAt"], after_me["lastSeenAt"]);
    assert!(
        after_heartbeat["lastPollAt"].is_null(),
        "heartbeat must not count as a task poll: {after_heartbeat}"
    );
    let _ = f.agent_get("/api/agent/chat?limit=5", &worker).await;
    assert!(presence_of(&f, &work_id, "worker-1").await["lastPollAt"].is_null());

    let created = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "查单任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await;
    let task_id = created["task"]["id"].as_str().unwrap().to_string();

    tokio::time::sleep(Duration::from_millis(15)).await;
    let _ = f.agent_get("/api/agent/next", &worker).await;
    let after_next = presence_of(&f, &work_id, "worker-1").await;
    let poll1 = after_next["lastPollAt"]
        .as_str()
        .unwrap_or_else(|| panic!("missing lastPollAt: {after_next}"))
        .to_string();

    tokio::time::sleep(Duration::from_millis(15)).await;
    let _ = f.agent_get("/api/agent/tasks", &worker).await;
    let after_tasks = presence_of(&f, &work_id, "worker-1").await;
    let poll2 = after_tasks["lastPollAt"].as_str().unwrap().to_string();
    assert_ne!(poll2, poll1, "GET /tasks should refresh lastPollAt");

    tokio::time::sleep(Duration::from_millis(15)).await;
    let _ = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &worker)
        .await;
    let after_detail = presence_of(&f, &work_id, "worker-1").await;
    let poll3 = after_detail["lastPollAt"].as_str().unwrap().to_string();
    assert_ne!(poll3, poll2, "GET /tasks?id= should refresh lastPollAt");

    tokio::time::sleep(Duration::from_millis(15)).await;
    let _ = f.agent_get("/api/agent/heartbeat", &worker).await;
    let after_beat2 = presence_of(&f, &work_id, "worker-1").await;
    assert_eq!(
        after_beat2["lastPollAt"].as_str().unwrap(),
        poll3,
        "heartbeat must not move lastPollAt"
    );
    assert_ne!(after_beat2["lastSeenAt"], after_detail["lastSeenAt"]);

    // Another never-polling member stays unknown (null) rather than borrowing presence time.
    let (worker2, _) = f.join(&work, "worker-2", "执行二").await;
    let _ = f.agent_get("/api/agent/heartbeat", &worker2).await;
    let p2 = presence_of(&f, &work_id, "worker-2").await;
    assert_eq!(p2["online"], true);
    assert!(p2["lastSeenAt"].is_string());
    assert!(p2["lastPollAt"].is_null());
}

#[tokio::test]
async fn ended_task_leftover_requests_are_not_pending_but_history_is_kept() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "结单请求",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 1 }),
        )
        .await;
    let work_id = work["id"].as_str().unwrap().to_string();
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let (source, _) = f.join(&work, "source-1", "资料员").await;

    let created = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "结单遗留", "owner": "worker-1", "reviewers": [] })),
        )
        .await;
    let id = created["task"]["id"].as_str().unwrap().to_string();
    let requested = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": id, "round": 1, "append": { "type": "request", "text": "请补资料", "target": "source-1" } })),
        )
        .await;
    let request_id = requested["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["type"] == "request")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let active_detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &source)
        .await;
    assert_eq!(active_detail["task"]["openRequests"], 1);
    assert_eq!(
        active_detail["task"]["pendingRequests"],
        json!([request_id])
    );
    assert_eq!(active_detail["task"]["leftoverRequests"], 0);

    // Report + accept leaves the request unanswered on a done task.
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": id, "round": 1, "append": { "type": "progress", "text": "处理" } })),
        )
        .await;
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": id, "round": 1, "append": { "type": "report", "text": "完成" } })),
        )
        .await;
    let done = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": id, "round": 1, "append": { "type": "decision", "text": "通过", "verdict": "accept" } })),
        )
        .await;
    assert_eq!(done["task"]["status"], "done");
    assert_eq!(done["task"]["openRequests"], 0);
    let detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &source)
        .await;
    assert_eq!(detail["task"]["openRequests"], 0);
    assert_eq!(detail["task"]["pendingRequests"], json!([]));
    assert_eq!(detail["task"]["leftoverRequests"], 1);
    assert_eq!(detail["task"]["leftoverRequestIds"], json!([request_id]));
    assert!(detail["task"]["actions"].as_array().unwrap().is_empty());
    assert!(detail["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["type"] == "request" && event["id"] == request_id));
    let source_next = f.agent_get("/api/agent/next", &source).await;
    assert!(source_next["nextAction"].is_null());
    assert!(source_next["waiting"].as_array().unwrap().is_empty());
    let task_view = find_task(&source_next, &id);
    assert_eq!(task_view["todo"], Value::Null);
    assert_eq!(task_view["state"], "done");
    assert!(source_next["instruction"]
        .as_str()
        .unwrap()
        .contains("没有分配给你的待办"));
    // The ended task's leftover request is not listed as a board responsibility.
    assert!(!source_next["responsibility"]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .any(|seat| seat["seatId"] == "source-1"));

    // Paused task: leftover visible but not actionable; resuming restores the open request.
    let paused_task = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "暂停遗留", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let paused_request = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": paused_task, "round": 1, "append": { "type": "request", "text": "暂停前请求", "target": "source-1" } })),
        )
        .await;
    let paused_rid = paused_request["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["type"] == "request")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "id": paused_task, "action": "pause" })),
        )
        .await;
    let paused_detail = f
        .agent_get(&format!("/api/agent/tasks?id={paused_task}"), &source)
        .await;
    assert_eq!(paused_detail["task"]["openRequests"], 0);
    assert_eq!(paused_detail["task"]["pendingRequests"], json!([]));
    assert_eq!(paused_detail["task"]["leftoverRequests"], 1);
    assert_eq!(
        paused_detail["task"]["leftoverRequestIds"],
        json!([paused_rid])
    );
    assert!(f.agent_get("/api/agent/next", &source).await["nextAction"].is_null());
    let _ = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "id": paused_task, "action": "resume" })),
        )
        .await;
    let resumed_detail = f
        .agent_get(&format!("/api/agent/tasks?id={paused_task}"), &source)
        .await;
    assert_eq!(resumed_detail["task"]["openRequests"], 1);
    assert_eq!(
        resumed_detail["task"]["pendingRequests"],
        json!([paused_rid])
    );
    assert_eq!(resumed_detail["task"]["leftoverRequests"], 0);
    assert_eq!(
        f.agent_get("/api/agent/next", &source).await["nextAction"]["body"]["append"]["type"],
        "material"
    );

    // Closed task also keeps history without counting as pending reply.
    let closed_task = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "关闭遗留", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let closed_req = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": closed_task, "round": 1, "append": { "type": "request", "text": "关闭前请求", "target": "source-1" } })),
        )
        .await;
    let closed_rid = closed_req["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["type"] == "request")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "id": closed_task, "action": "close" })),
        )
        .await;
    let closed_detail = f
        .agent_get(&format!("/api/agent/tasks?id={closed_task}"), &source)
        .await;
    assert_eq!(closed_detail["task"]["openRequests"], 0);
    assert_eq!(closed_detail["task"]["pendingRequests"], json!([]));
    assert_eq!(closed_detail["task"]["leftoverRequests"], 1);
    assert_eq!(
        closed_detail["task"]["leftoverRequestIds"],
        json!([closed_rid])
    );
    assert!(closed_detail["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["type"] == "request" && event["id"] == closed_rid));
}

#[tokio::test]
async fn responsibility_fields_and_idle_board_responsibility_are_consistent() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "责任席核对",
            json!({ "mode": "collab", "reviewers": 1, "workers": 2, "sources": 0 }),
        )
        .await;
    let work_id = work["id"].as_str().unwrap().to_string();
    let (decision, _) = f.join(&work, "decision", "决策者").await;
    let (worker1, _) = f.join(&work, "worker-1", "执行一").await;
    let (worker2, _) = f.join(&work, "worker-2", "执行二").await;
    let (reviewer, _) = f.join(&work, "reviewer-1", "评审一").await;

    let id = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "待裁决任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Pending: worker-1 is responsible; worker-2 sees board responsibility instead of bare idle.
    let w2_detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &worker2)
        .await;
    assert_eq!(w2_detail["task"]["responsibleSeat"], "worker-1");
    assert_eq!(w2_detail["task"]["responsibleSeats"], json!(["worker-1"]));
    assert!(w2_detail["task"]["responsibleName"]
        .as_str()
        .unwrap()
        .contains("执行一"));
    assert!(w2_detail["task"]["nextStep"]
        .as_str()
        .unwrap()
        .contains("待开工"));
    let w2_next = f.agent_get("/api/agent/next", &worker2).await;
    assert!(w2_next["nextAction"].is_null());
    assert!(w2_next["waiting"].as_array().unwrap().is_empty());
    let w2_summary = find_task(&w2_next, &id);
    for key in [
        "responsibleSeat",
        "responsibleSeats",
        "responsibleName",
        "nextStep",
        "todo",
        "todos",
        "state",
        "waiting",
        "started",
        "dependsOn",
    ] {
        assert_eq!(w2_summary[key], w2_detail["task"][key], "consistency {key}");
    }
    let resp_seats = w2_next["responsibility"]["seats"].as_array().unwrap();
    assert!(resp_seats.iter().any(|seat| seat["seatId"] == "worker-1"
        && seat["count"] == 1
        && seat["nextStep"].as_str().unwrap().contains("待开工")));
    let instr = w2_next["instruction"].as_str().unwrap();
    assert!(instr.contains("没有分配给你的待办"), "{instr}");
    assert!(instr.contains("当前责任席："), "{instr}");
    assert!(instr.contains("执行一"), "{instr}");
    let w2_list = f.agent_get("/api/agent/tasks", &worker2).await;
    let list_task = find_task(&w2_list, &id);
    for key in [
        "responsibleSeat",
        "responsibleSeats",
        "responsibleName",
        "nextStep",
    ] {
        assert_eq!(
            list_task[key], w2_detail["task"][key],
            "list consistency {key}"
        );
    }

    // Start work -> next step becomes continue, still worker-1 responsible.
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": id, "round": 1, "append": { "type": "progress", "text": "开工" } })),
        )
        .await;
    let started_detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &worker2)
        .await;
    assert_eq!(started_detail["task"]["responsibleSeat"], "worker-1");
    assert!(started_detail["task"]["nextStep"]
        .as_str()
        .unwrap()
        .contains("续做"));

    // Report -> decision: worker-1 waits for decision; worker-2 sees decision as responsible.
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": id, "round": 1, "append": { "type": "report", "text": "报告" } })),
        )
        .await;
    let w1_wait = f.agent_get("/api/agent/next", &worker1).await;
    assert!(w1_wait["nextAction"].is_null());
    assert_eq!(w1_wait["waiting"][0]["reason"], "decision");
    assert_eq!(w1_wait["waiting"][0]["responsibleSeat"], "decision");
    assert!(w1_wait["waiting"][0]["nextStep"]
        .as_str()
        .unwrap()
        .contains("决策席裁决"));
    assert!(w1_wait["instruction"].as_str().unwrap().contains("等待中"));
    assert!(w1_wait["instruction"]
        .as_str()
        .unwrap()
        .contains("当前责任席：决策"));
    assert!(!w1_wait["instruction"].as_str().unwrap().contains("。。"));

    let w2_wait = f.agent_get("/api/agent/next", &worker2).await;
    assert!(w2_wait["nextAction"].is_null());
    assert!(w2_wait["waiting"].as_array().unwrap().is_empty());
    assert!(w2_wait["responsibility"]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .any(|seat| seat["seatId"] == "decision" && seat["count"] == 1));
    let w2_wait_instr = w2_wait["instruction"].as_str().unwrap();
    assert!(
        w2_wait_instr.contains("当前没有分配给你的待办"),
        "{w2_wait_instr}"
    );
    assert!(
        w2_wait_instr.contains("当前责任席：决策 · 决策者"),
        "{w2_wait_instr}"
    );
    assert!(w2_wait_instr.contains("等待决策席裁决"), "{w2_wait_instr}");
    assert_eq!(find_task(&w2_wait, &id)["responsibleSeat"], "decision");
    assert_eq!(find_task(&w2_wait, &id)["nextStep"], "等待决策席裁决");

    let dec_next = f.agent_get("/api/agent/next", &decision).await;
    assert_eq!(dec_next["nextAction"]["body"]["append"]["type"], "decision");
    assert_eq!(find_task(&dec_next, &id)["responsibleSeat"], "decision");
    assert!(dec_next["responsibility"]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .any(|seat| seat["seatId"] == "decision"));

    // Review responsibility goes to pending reviewers.
    let review_id = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(
                json!({ "title": "待评审任务", "owner": "worker-1", "reviewers": ["reviewer-1"] }),
            ),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": review_id, "round": 1, "append": { "type": "progress", "text": "开工" } })),
        )
        .await;
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": review_id, "round": 1, "append": { "type": "report", "text": "报告" } })),
        )
        .await;
    let review_detail = f
        .agent_get(&format!("/api/agent/tasks?id={review_id}"), &worker2)
        .await;
    assert_eq!(review_detail["task"]["responsibleSeat"], "reviewer-1");
    assert_eq!(
        review_detail["task"]["responsibleSeats"],
        json!(["reviewer-1"])
    );
    assert!(review_detail["task"]["nextStep"]
        .as_str()
        .unwrap()
        .contains("评审"));
    let reviewer_next = f.agent_get("/api/agent/next", &reviewer).await;
    assert_eq!(
        reviewer_next["nextAction"]["body"]["append"]["type"],
        "review"
    );
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&reviewer),
            Some(json!({ "id": review_id, "round": 1, "append": { "type": "review", "verdict": "approve", "text": "通过" } })),
        )
        .await;
    let after_review = f
        .agent_get(&format!("/api/agent/tasks?id={review_id}"), &worker2)
        .await;
    assert_eq!(after_review["task"]["status"], "decision");
    assert_eq!(after_review["task"]["responsibleSeat"], "decision");
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": review_id, "round": 1, "append": { "type": "decision", "verdict": "accept", "text": "通过" } })),
        )
        .await;
    let accepted = f
        .agent_get(&format!("/api/agent/tasks?id={review_id}"), &worker2)
        .await;
    assert_eq!(accepted["task"]["status"], "done");
    assert!(accepted["task"]["responsibleSeat"].is_null());
    assert!(accepted["task"]["responsibleSeats"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(accepted["task"]["nextStep"], "任务已完成");

    // Blocked and paused responsibilities.
    let block_id = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "阻塞任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": block_id, "round": 1, "append": { "type": "progress", "text": "开工" } })),
        )
        .await;
    let _ = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker1),
            Some(json!({ "id": block_id, "status": "blocked", "append": { "type": "note", "text": "缺环境" } })),
        )
        .await;
    let blocked_detail = f
        .agent_get(&format!("/api/agent/tasks?id={block_id}"), &worker2)
        .await;
    assert_eq!(blocked_detail["task"]["responsibleSeat"], "worker-1");
    assert!(blocked_detail["task"]["nextStep"]
        .as_str()
        .unwrap()
        .contains("恢复"));
    let w1_block = f.agent_get("/api/agent/next", &worker1).await;
    let block_wait = w1_block["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["taskId"] == block_id)
        .unwrap_or_else(|| panic!("blocked waiting entry missing: {w1_block}"));
    assert_eq!(block_wait["reason"], "blocked");
    assert_eq!(block_wait["responsibleSeat"], "worker-1");
    let _ = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "id": block_id, "action": "pause" })),
        )
        .await;
    let paused_detail = f
        .agent_get(&format!("/api/agent/tasks?id={block_id}"), &worker2)
        .await;
    assert_eq!(paused_detail["task"]["responsibleSeat"], "admin");
    assert_eq!(paused_detail["task"]["responsibleName"], "管理员");
    assert!(paused_detail["task"]["nextStep"]
        .as_str()
        .unwrap()
        .contains("管理员恢复"));
    let _ = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "id": block_id, "action": "close" })),
        )
        .await;
    let closed_detail = f
        .agent_get(&format!("/api/agent/tasks?id={block_id}"), &worker2)
        .await;
    assert!(closed_detail["task"]["responsibleSeat"].is_null());
    assert_eq!(closed_detail["task"]["nextStep"], "任务已关闭，仅查看");

    // Dependency waiting points responsibility to the upstream owner and explains the prerequisite.
    let dep_id = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "下游任务",
                "owner": "worker-2",
                "reviewers": [],
                "dependsOn": [{ "taskId": id, "condition": "accepted" }]
            })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let dep_detail = f
        .agent_get(&format!("/api/agent/tasks?id={dep_id}"), &worker2)
        .await;
    assert_eq!(dep_detail["task"]["state"], "waiting_dependency");
    assert_eq!(dep_detail["task"]["responsibleSeat"], "decision");
    assert!(dep_detail["task"]["nextStep"]
        .as_str()
        .unwrap()
        .contains("前置任务"));
    assert!(dep_detail["task"]["nextStep"]
        .as_str()
        .unwrap()
        .contains("待裁决任务"));
}

#[tokio::test]
async fn work_permissions_workid_routing_and_relay_isolation_stay_intact() {
    let f = Fixture::new(&[]).await;
    let work_a = f
        .create_work(
            "权限A",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let work_b = f
        .create_work(
            "权限B",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let id_a = work_a["id"].as_str().unwrap().to_string();
    let id_b = work_b["id"].as_str().unwrap().to_string();
    let (decision_a, _) = f.join(&work_a, "decision", "决策A").await;
    let (decision_b, _) = f.join(&work_b, "decision", "决策B").await;
    let (worker_a, _) = f.join(&work_a, "worker-1", "执行A").await;
    let task_a = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision_a),
            Some(json!({ "title": "A 任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let task_b = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision_b),
            Some(json!({ "title": "B 任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Member token is scoped to its own Work even with a workId query or foreign task id.
    let me = f.agent_get("/api/agent/me", &worker_a).await;
    assert_eq!(me["work"]["id"], id_a);
    let (status, _) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks?workId={id_b}"),
            Some(&worker_a),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks?id={task_b}"),
            Some(&worker_a),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let own_list = f.agent_get("/api/agent/tasks", &worker_a).await;
    assert_eq!(own_list["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(own_list["tasks"][0]["id"], task_a);
    // Admin can still see both works and scoped details.
    let all_works = f.agent_get("/api/agent/works", &f.admin).await;
    assert!(all_works["works"]
        .as_array()
        .unwrap()
        .iter()
        .any(|work| work["id"] == id_b));

    // Long task preserves relay behavior and does not grow collab-only fields; its next poll still counts as polling.
    let long = f
        .create_work(
            "接力隔离",
            json!({ "mode": "long_task", "workers": 1, "reviewers": 0, "sources": 0, "brief": "接力要求" }),
        )
        .await;
    let long_id = long["id"].as_str().unwrap().to_string();
    let (long_worker, _) = f.join(&long, "worker-1", "接力执行").await;
    let long_next = f.agent_get("/api/agent/next", &long_worker).await;
    assert_eq!(long_next["mode"], "long_task");
    assert_eq!(long_next["nextAction"]["body"]["action"], "take");
    assert!(long_next.get("responsibility").is_none());
    let long_presence = presence_of(&f, &long_id, "worker-1").await;
    assert!(long_presence["lastPollAt"].is_string());
    let long_task = long["longTaskId"].as_str().unwrap();
    let long_detail = f
        .agent_get(
            &format!("/api/agent/tasks?workId={long_id}&id={long_task}"),
            &f.admin,
        )
        .await;
    assert!(long_detail["task"].get("responsibleSeat").is_none());
    assert!(long_detail["task"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|action| action == "note"));
}
