use super::*;

fn find_task<'a>(tasks: &'a Value, id: &str) -> &'a Value {
    tasks["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == id)
        .unwrap_or_else(|| panic!("task {id} not in {tasks}"))
}

#[tokio::test]
async fn collab_order_dependency_wait_and_auto_start_are_consistent() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "普通协作排序",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;

    let upstream = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "先决任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let downstream = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "下游测试",
                "priority": "high",
                "owner": "worker-1",
                "reviewers": [],
                "dependsOn": [{"taskId": upstream, "condition": "report", "round": 1}]
            })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let accepted_after = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "必须裁决通过",
                "owner": "worker-1",
                "reviewers": [],
                "dependsOn": [{"taskId": upstream, "condition": "accepted"}]
            })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let next = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(next["nextAction"]["body"]["id"], upstream);
    assert_eq!(next["nextAction"]["body"]["append"]["type"], "progress");
    assert_eq!(
        next["nextAction"]["readFirst"],
        format!("/api/agent/tasks?id={upstream}")
    );
    assert!(next["instruction"].as_str().unwrap().contains("尚未开工"));
    // upstream is first even though downstream is high priority and created later.
    let summary_ids: Vec<&str> = next["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        summary_ids,
        vec![
            upstream.as_str(),
            downstream.as_str(),
            accepted_after.as_str()
        ]
    );
    assert_eq!(next["tasks"][0]["state"], "assigned");
    assert_eq!(next["tasks"][1]["state"], "waiting_dependency");
    assert_eq!(next["tasks"][1]["waiting"]["reason"], "dependency");
    assert_eq!(
        next["tasks"][1]["waiting"]["blockedBy"][0]["taskId"],
        upstream
    );
    assert_eq!(next["tasks"][2]["state"], "waiting_dependency");
    let waiting = next["waiting"].as_array().unwrap();
    assert_eq!(waiting.len(), 2);
    assert!(waiting.iter().any(|item| item["taskId"] == downstream
        && item["reason"] == "dependency"
        && item["resume"].as_str().unwrap().contains("/next")));

    // Detail / list / next all agree on the same task fields.
    let list = f.agent_get("/api/agent/tasks", &worker).await;
    let detail = f
        .agent_get(&format!("/api/agent/tasks?id={downstream}"), &worker)
        .await;
    for key in ["todo", "todos", "state", "waiting", "started", "dependsOn"] {
        assert_eq!(next["tasks"][1][key], list["tasks"][1][key], "list {key}");
        assert_eq!(next["tasks"][1][key], detail["task"][key], "detail {key}");
    }
    assert_eq!(detail["task"]["dependsOn"][0]["satisfied"], false);
    assert_eq!(detail["task"]["dependsOn"][0]["title"], "先决任务");
    assert_eq!(detail["task"]["dependsOn"][0]["round"], 1);

    // Dependencies gate progress/report/start; notes remain allowed.
    let blocked = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": downstream, "round": 1, "append": { "type": "progress", "text": "提前开工" } })),
        )
        .await;
    assert_eq!(blocked.0, StatusCode::CONFLICT);
    let blocked_status = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": downstream, "status": "in_progress" })),
        )
        .await;
    assert_eq!(blocked_status.0, StatusCode::CONFLICT);
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": downstream, "append": { "type": "note", "text": "先记一条说明" } })),
    )
    .await;

    // Title edits and notes never reorder tasks.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": downstream, "title": "下游测试（改名）" })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": upstream, "title": "先决任务（改名）" })),
    )
    .await;
    let list_after = f.agent_get("/api/agent/tasks", &worker).await;
    let ids_after: Vec<&str> = list_after["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids_after,
        vec![
            upstream.as_str(),
            downstream.as_str(),
            accepted_after.as_str()
        ]
    );
    // Repeated polling has no side effects and still does not start anything.
    let before = f
        .agent_get(&format!("/api/agent/tasks?id={upstream}"), &worker)
        .await["task"]["eventCount"]
        .as_i64()
        .unwrap();
    let again = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(again["nextAction"]["body"]["id"], upstream);
    assert_eq!(
        f.agent_get(&format!("/api/agent/tasks?id={upstream}"), &worker)
            .await["task"]["eventCount"]
            .as_i64()
            .unwrap(),
        before
    );

    // First progress auto-promotes pending to in_progress without adding a status event.
    let started = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": upstream, "round": 1, "append": { "type": "progress", "text": "开始处理" } })),
        )
        .await["task"]
        .clone();
    assert_eq!(started["status"], "in_progress");
    assert_eq!(started["eventCount"], before + 1);
    assert_eq!(started["state"], "in_progress");
    assert_eq!(started["started"], true);
    let continued = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(continued["nextAction"]["body"]["id"], upstream);
    assert!(
        continued["instruction"]
            .as_str()
            .unwrap()
            .contains("已开工"),
        "{}",
        continued["instruction"]
    );

    // Reporting round 1 satisfies the report dependency, while accepted still waits.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": upstream, "round": 1, "append": { "type": "report", "text": "首轮完成" } })),
    )
    .await;
    let after_report = f.agent_get("/api/agent/next", &worker).await;
    let downstream_view = find_task(&after_report, &downstream);
    assert_eq!(downstream_view["state"], "assigned");
    assert_eq!(downstream_view["todos"], json!(["execute"]));
    assert_eq!(downstream_view["dependsOn"][0]["satisfied"], true);
    assert_eq!(
        find_task(&after_report, &accepted_after)["state"],
        "waiting_dependency"
    );
    assert_eq!(after_report["nextAction"]["body"]["id"], downstream);
    // Upstream now waits for decision and is listed as waiting without hiding downstream.
    assert!(after_report["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["taskId"] == upstream && item["reason"] == "decision"));

    // accepted requires a real decision accept.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": upstream, "round": 1, "append": { "type": "decision", "text": "通过", "verdict": "accept" } })),
    )
    .await;
    let after_accept = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(
        find_task(&after_accept, &accepted_after)["state"],
        "assigned"
    );
    assert_eq!(
        find_task(&after_accept, &accepted_after)["dependsOn"][0]["satisfied"],
        true
    );
    assert_eq!(find_task(&after_accept, &upstream)["state"], "done");
}

#[tokio::test]
async fn collab_round_specific_dependencies_follow_report_rework_and_accept() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "轮次前置",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;

    let upstream = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "上游任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // A legacy task without dependsOn remains usable and returns an empty list.
    let legacy = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "无前置旧任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let legacy_detail = f
        .agent_get(&format!("/api/agent/tasks?id={legacy}"), &worker)
        .await;
    assert_eq!(legacy_detail["task"]["dependsOn"], json!([]));
    let legacy_edit = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": legacy, "title": "无前置旧任务（改名）" })),
        )
        .await;
    assert_eq!(legacy_edit["task"]["dependsOn"], json!([]));
    let legacy_after = f
        .agent_get(&format!("/api/agent/tasks?id={legacy}"), &worker)
        .await;
    assert!(legacy_after["task"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|action| action == "progress"));

    let round2 = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "需第2轮报告",
                "owner": "worker-1",
                "reviewers": [],
                "dependsOn": [{ "taskId": upstream, "condition": "report", "round": 2 }]
            })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let any_report = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "任一轮报告",
                "owner": "worker-1",
                "reviewers": [],
                "dependsOn": [{ "taskId": upstream, "condition": "report" }]
            })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let accepted2 = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "需第2轮验收",
                "owner": "worker-1",
                "reviewers": [],
                "dependsOn": [{ "taskId": upstream, "condition": "accepted", "round": 2 }]
            })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Unauthorized create with valid dependsOn is rejected before any write.
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks",
            Some(&worker),
            Some(json!({
                "title": "越权创建",
                "owner": "worker-1",
                "reviewers": [],
                "dependsOn": [{ "taskId": upstream, "condition": "report" }]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Round 1 report must never satisfy a round 2 report requirement.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": upstream, "round": 1, "append": { "type": "progress", "text": "首轮开工" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": upstream, "round": 1, "append": { "type": "report", "text": "首轮报告" } })),
    )
    .await;
    let after_round1 = f.agent_get("/api/agent/next", &worker).await;
    let list_round1 = f.agent_get("/api/agent/tasks", &worker).await;
    let detail_round2 = f
        .agent_get(&format!("/api/agent/tasks?id={round2}"), &worker)
        .await;
    let detail_accepted2 = f
        .agent_get(&format!("/api/agent/tasks?id={accepted2}"), &worker)
        .await;
    for view in [
        find_task(&after_round1, &round2),
        find_task(&list_round1, &round2),
        &detail_round2["task"],
    ] {
        assert_eq!(view["state"], "waiting_dependency");
        assert_eq!(view["waiting"]["reason"], "dependency");
        assert_eq!(view["dependsOn"][0]["satisfied"], false);
        assert_eq!(view["dependsOn"][0]["round"], 2);
        assert_eq!(view["dependsOn"][0]["currentRound"], 1);
        assert_eq!(view["dependsOn"][0]["title"], "上游任务");
    }
    assert_eq!(detail_round2["task"]["actions"], json!(["note", "request"]));
    assert_eq!(detail_round2["task"]["statuses"], json!([]));
    assert_eq!(find_task(&after_round1, &any_report)["state"], "assigned");
    assert_eq!(
        find_task(&after_round1, &any_report)["dependsOn"][0]["satisfied"],
        true
    );
    for view in [
        find_task(&after_round1, &accepted2),
        find_task(&list_round1, &accepted2),
        &detail_accepted2["task"],
    ] {
        assert_eq!(view["state"], "waiting_dependency");
        assert_eq!(view["dependsOn"][0]["satisfied"], false);
        assert_eq!(view["dependsOn"][0]["round"], 2);
    }
    // Blocked owner still cannot submit progress/report or force in_progress.
    for body in [
        json!({ "id": round2, "round": 1, "append": { "type": "progress", "text": "越过第2轮前置" } }),
        json!({ "id": round2, "round": 1, "append": { "type": "report", "text": "越过第2轮前置" } }),
        json!({ "id": round2, "status": "in_progress" }),
    ] {
        let (status, _) = f
            .request(
                Method::POST,
                "/api/agent/tasks/update",
                Some(&worker),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    // Rejecting round 1 starts round 2; round 1 report still does not satisfy round 2.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({
            "id": upstream,
            "round": 1,
            "append": { "type": "decision", "verdict": "revise", "text": "退回重做" }
        })),
    )
    .await;
    let revised = f
        .agent_get(&format!("/api/agent/tasks?id={upstream}"), &worker)
        .await["task"]
        .clone();
    assert_eq!(revised["round"], 2);
    assert_eq!(revised["status"], "in_progress");
    let after_revise = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(
        find_task(&after_revise, &round2)["state"],
        "waiting_dependency"
    );
    assert_eq!(
        find_task(&after_revise, &round2)["dependsOn"][0]["satisfied"],
        false
    );
    assert_eq!(
        find_task(&after_revise, &accepted2)["state"],
        "waiting_dependency"
    );

    // Only the round 2 report satisfies the round 2 report dependency.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": upstream, "round": 2, "append": { "type": "progress", "text": "第二轮开工" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": upstream, "round": 2, "append": { "type": "report", "text": "第二轮报告" } })),
    )
    .await;
    let after_round2 = f.agent_get("/api/agent/next", &worker).await;
    let list_round2 = f.agent_get("/api/agent/tasks", &worker).await;
    let detail_round2_ready = f
        .agent_get(&format!("/api/agent/tasks?id={round2}"), &worker)
        .await;
    for view in [
        find_task(&after_round2, &round2),
        find_task(&list_round2, &round2),
        &detail_round2_ready["task"],
    ] {
        assert_eq!(view["state"], "assigned");
        assert_eq!(view["todos"], json!(["execute"]));
        assert_eq!(view["dependsOn"][0]["satisfied"], true);
        assert_eq!(view["dependsOn"][0]["currentRound"], 2);
        assert_eq!(view["dependsOn"][0]["status"], "decision");
    }
    assert!(detail_round2_ready["task"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|action| action == "report"));
    assert!(detail_round2_ready["task"]["statuses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|status| status == "in_progress"));
    assert!(after_round2["alternatives"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["body"]["id"] == round2 && item["body"]["append"]["type"] == "progress"));
    // Accepted dependency still waits until the matching round is accepted.
    assert_eq!(
        find_task(&after_round2, &accepted2)["state"],
        "waiting_dependency"
    );
    assert_eq!(
        find_task(&after_round2, &accepted2)["dependsOn"][0]["satisfied"],
        false
    );

    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({
            "id": upstream,
            "round": 2,
            "append": { "type": "decision", "verdict": "accept", "text": "第二轮验收通过" }
        })),
    )
    .await;
    let after_accept = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(find_task(&after_accept, &accepted2)["state"], "assigned");
    assert_eq!(
        find_task(&after_accept, &accepted2)["dependsOn"][0]["satisfied"],
        true
    );
    assert_eq!(
        find_task(&after_accept, &accepted2)["dependsOn"][0]["currentRound"],
        2
    );

    // Editing unrelated fields preserves dependencies; explicit [] clears them.
    let edited = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": round2, "title": "需第2轮报告（改名）" })),
        )
        .await;
    assert_eq!(edited["task"]["title"], "需第2轮报告（改名）");
    assert_eq!(edited["task"]["dependsOn"].as_array().unwrap().len(), 1);
    assert_eq!(edited["task"]["dependsOn"][0]["taskId"], upstream);
    assert_eq!(edited["task"]["dependsOn"][0]["round"], 2);
    let readback = f
        .agent_get(&format!("/api/agent/tasks?id={round2}"), &decision)
        .await;
    assert_eq!(readback["task"]["dependsOn"].as_array().unwrap().len(), 1);
    let cleared = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": round2, "dependsOn": [] })),
        )
        .await;
    assert_eq!(cleared["task"]["dependsOn"], json!([]));
    let after_clear = f
        .agent_get(&format!("/api/agent/tasks?id={round2}"), &worker)
        .await;
    assert_eq!(after_clear["task"]["dependsOn"], json!([]));

    // Relay work keeps its own contract and rejects dependsOn without mutation.
    let long_work = f
        .create_work(
            "接力前置隔离",
            json!({ "mode": "long_task", "workers": 1, "reviewers": 0, "sources": 0, "brief": "接力要求" }),
        )
        .await;
    let long_id = long_work["id"].as_str().unwrap();
    let long_task = long_work["longTaskId"].as_str().unwrap();
    let (status, value) = f
        .request(
            Method::POST,
            &format!("/api/agent/tasks/update?workId={long_id}"),
            Some(&f.admin),
            Some(json!({ "id": long_task, "dependsOn": [] })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(value["error"]
        .as_str()
        .unwrap()
        .contains("不支持 dependsOn"));
    let long_detail = f
        .agent_get(
            &format!("/api/agent/tasks?workId={long_id}&id={long_task}"),
            &f.admin,
        )
        .await;
    assert!(long_detail["task"].get("dependsOn").is_none());
}

#[tokio::test]
async fn collab_priority_and_creation_order_are_stable() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "优先级",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let first = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "普通一", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let second = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "普通二", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let high = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "高优先", "priority": "high", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let next = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(next["nextAction"]["body"]["id"], high);
    // Non-primary actionable tasks remain discoverable through alternatives.
    let alternatives = next["alternatives"].as_array().unwrap();
    assert!(alternatives
        .iter()
        .any(|a| a["body"]["id"] == first && a["body"]["append"]["type"] == "progress"));
    assert!(alternatives
        .iter()
        .any(|a| a["body"]["id"] == second && a["body"]["append"]["type"] == "progress"));
    assert!(alternatives
        .iter()
        .any(|a| a["body"]["id"] == high && a["body"]["append"]["type"] == "report"));
    let ids: Vec<&str> = next["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![high.as_str(), first.as_str(), second.as_str()]);
    // A note on the first task still does not jump it ahead.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": first, "append": { "type": "note", "text": "补充" } })),
    )
    .await;
    let after_list = f.agent_get("/api/agent/tasks", &worker).await;
    let ids_after: Vec<&str> = after_list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids_after,
        vec![high.as_str(), first.as_str(), second.as_str()]
    );
}

#[tokio::test]
async fn collab_dependency_validation_rejects_bad_edges() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "依赖校验",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let other = f
        .create_work(
            "另一个Work",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (other_decision, _) = f.join(&other, "decision", "决策二").await;
    let foreign_task = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&other_decision),
            Some(json!({ "title": "别的目录任务", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let first = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "任务一", "owner": "worker-1", "reviewers": [] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let second = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "任务二",
                "owner": "worker-1",
                "reviewers": [],
                "dependsOn": [{"taskId": first, "condition": "accepted"}]
            })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let invalid_creates = [
        json!({ "title": "a", "owner": "worker-1", "reviewers": [], "dependsOn": [{"taskId": foreign_task, "condition": "report"}] }),
        json!({ "title": "a", "owner": "worker-1", "reviewers": [], "dependsOn": [{"taskId": "missing-id", "condition": "report"}] }),
        json!({ "title": "a", "owner": "worker-1", "reviewers": [], "dependsOn": [{"taskId": first, "condition": "done"}] }),
        json!({ "title": "a", "owner": "worker-1", "reviewers": [], "dependsOn": [{"taskId": first, "condition": "report", "round": 0}] }),
        json!({ "title": "a", "owner": "worker-1", "reviewers": [], "dependsOn": [{"taskId": first, "condition": "report"}, {"taskId": first, "condition": "accepted"}] }),
        json!({ "title": "a", "owner": "worker-1", "reviewers": [], "dependsOn": [{"taskId": first, "condition": "report", "extra": true}] }),
        json!({ "title": "a", "owner": "worker-1", "reviewers": [], "dependsOn": "bad" }),
    ];
    for body in invalid_creates {
        let (status, value) = f
            .request(
                Method::POST,
                "/api/agent/tasks",
                Some(&decision),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
    }
    // Self dependency and cycle (first -> second -> first) are rejected.
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": first, "dependsOn": [{"taskId": first, "condition": "report"}] })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": first, "dependsOn": [{"taskId": second, "condition": "report"}] })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Only decision/admin may change prerequisites.
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&f.join(&work, "worker-1", "执行").await.0),
            Some(json!({ "id": first, "dependsOn": [] })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Valid replace and clear preserve the same task id.
    let updated = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": second, "dependsOn": [{"taskId": first, "condition": "report", "round": 1}] })),
        )
        .await;
    assert_eq!(updated["task"]["id"], second);
    assert_eq!(updated["task"]["dependsOn"][0]["condition"], "report");
    assert_eq!(updated["task"]["dependsOn"][0]["round"], 1);
    let cleared = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": second, "dependsOn": [] })),
        )
        .await;
    assert!(cleared["task"]["dependsOn"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn collab_rework_blocked_pause_and_close_never_prompt_immediate_execution() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "返工与阻塞",
            json!({ "mode": "collab", "reviewers": 1, "workers": 1, "sources": 0 }),
        )
        .await;
    let work_id = work["id"].as_str().unwrap().to_string();
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let (reviewer, _) = f.join(&work, "reviewer-1", "评审").await;
    let id = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "返工单", "owner": "worker-1", "reviewers": ["reviewer-1"] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Round 1 work.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(
            json!({ "id": id, "round": 1, "append": { "type": "progress", "text": "第一轮进度" } }),
        ),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": id, "round": 1, "append": { "type": "report", "text": "第一轮报告" } })),
    )
    .await;
    // Reviewer sees review template; decision sees waiting until review completes.
    let review_next = f.agent_get("/api/agent/next", &reviewer).await;
    assert_eq!(review_next["nextAction"]["body"]["id"], id);
    assert_eq!(
        review_next["nextAction"]["body"]["append"]["type"],
        "review"
    );
    assert_eq!(review_next["tasks"][0]["todo"], "review");
    let decision_wait = f.agent_get("/api/agent/next", &decision).await;
    assert!(decision_wait["nextAction"].is_null());
    assert_eq!(decision_wait["waiting"][0]["reason"], "review");
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&reviewer),
        Some(json!({ "id": id, "round": 1, "append": { "type": "review", "verdict": "approve", "text": "通过" } })),
    )
    .await;
    let decide_next = f.agent_get("/api/agent/next", &decision).await;
    assert_eq!(decide_next["nextAction"]["body"]["id"], id);
    assert_eq!(
        decide_next["nextAction"]["body"]["append"]["type"],
        "decision"
    );

    // Revise: same task id, round 2, status in_progress, but no current-round execution yet.
    let revised = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": id, "round": 1, "append": { "type": "decision", "verdict": "revise", "text": "需要补充" } })),
        )
        .await["task"]
        .clone();
    assert_eq!(revised["id"], id);
    assert_eq!(revised["round"], 2);
    assert_eq!(revised["status"], "in_progress");
    // The response is from the decision seat's view; the worker's detail shows a fresh unstarted round.
    let worker_detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &worker)
        .await;
    assert_eq!(worker_detail["task"]["state"], "assigned");
    assert_eq!(worker_detail["task"]["started"], false);
    assert_eq!(worker_detail["task"]["todos"], json!(["execute"]));
    let after_revise = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(after_revise["nextAction"]["body"]["id"], id);
    assert_eq!(after_revise["nextAction"]["body"]["round"], 2);
    let instruction = after_revise["instruction"].as_str().unwrap();
    assert!(
        instruction.contains("第 2 轮") && instruction.contains("尚未开工"),
        "{instruction}"
    );
    // Old round progress is not accepted as the new round round field.
    let stale = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": id, "round": 1, "append": { "type": "progress", "text": "旧轮" } })),
        )
        .await;
    assert_eq!(stale.0, StatusCode::CONFLICT);
    // New round progress moves to started/continue.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(
            json!({ "id": id, "round": 2, "append": { "type": "progress", "text": "第二轮进度" } }),
        ),
    )
    .await;
    let continued = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(continued["tasks"][0]["state"], "in_progress");
    assert_eq!(continued["tasks"][0]["started"], true);
    assert!(continued["instruction"]
        .as_str()
        .unwrap()
        .contains("已开工"));

    // Blocked is never offered as immediate execution.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": id, "status": "blocked", "append": { "type": "note", "text": "缺少环境" } })),
    )
    .await;
    let blocked = f.agent_get("/api/agent/next", &worker).await;
    assert!(blocked["nextAction"].is_null());
    assert_eq!(blocked["tasks"][0]["state"], "blocked");
    assert_eq!(blocked["tasks"][0]["todo"], Value::Null);
    assert_eq!(blocked["tasks"][0]["waiting"]["reason"], "blocked");
    assert_eq!(blocked["waiting"][0]["taskId"], id);
    assert!(blocked["instruction"].as_str().unwrap().contains("等待中"));
    let detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &worker)
        .await;
    assert!(detail["task"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a == "note"));
    assert!(detail["task"]["statuses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s == "in_progress"));
    // Legal unblock resumes as continue.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": id, "status": "in_progress" })),
    )
    .await;
    let resumed = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(resumed["nextAction"]["body"]["id"], id);
    assert_eq!(resumed["tasks"][0]["state"], "in_progress");

    // Pause and close never trigger execution; waiting reason is explicit.
    f.ok(
        Method::POST,
        &format!("/api/agent/tasks/control?workId={work_id}"),
        Some(&f.admin),
        Some(json!({ "id": id, "action": "pause" })),
    )
    .await;
    let paused = f.agent_get("/api/agent/next", &worker).await;
    assert!(paused["nextAction"].is_null());
    assert_eq!(paused["tasks"][0]["state"], "paused");
    assert_eq!(paused["waiting"][0]["reason"], "paused");
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(
                json!({ "id": id, "round": 2, "append": { "type": "progress", "text": "暂停中" } }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    f.ok(
        Method::POST,
        &format!("/api/agent/tasks/control?workId={work_id}"),
        Some(&f.admin),
        Some(json!({ "id": id, "action": "resume" })),
    )
    .await;
    f.ok(
        Method::POST,
        &format!("/api/agent/tasks/control?workId={work_id}"),
        Some(&f.admin),
        Some(json!({ "id": id, "action": "close" })),
    )
    .await;
    let closed = f.agent_get("/api/agent/next", &worker).await;
    assert!(closed["nextAction"].is_null());
    assert_eq!(closed["tasks"][0]["state"], "closed");
    assert_eq!(closed["waiting"][0]["reason"], "closed");
}

#[tokio::test]
async fn collab_material_and_execute_coexist_and_roles_stay_separate() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "待回复与执行",
            json!({ "mode": "collab", "reviewers": 1, "workers": 1, "sources": 1 }),
        )
        .await;
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let (reviewer, _) = f.join(&work, "reviewer-1", "评审").await;
    let (source, _) = f.join(&work, "source-1", "资料员").await;
    let id = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "资料与执行并行", "owner": "worker-1", "reviewers": ["reviewer-1"] })),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Reviewer asks the worker for material before work starts.
    let requested = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&reviewer),
            Some(json!({ "id": id, "round": 1, "append": { "type": "request", "text": "请补充日志", "target": "worker-1" } })),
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
    let next = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(next["tasks"][0]["todos"], json!(["material", "execute"]));
    assert_eq!(next["tasks"][0]["todo"], "material");
    assert_eq!(next["tasks"][0]["state"], "pending_reply");
    assert_eq!(next["nextAction"]["body"]["append"]["type"], "material");
    assert_eq!(next["nextAction"]["body"]["append"]["replyTo"], request_id);
    let alternatives = next["alternatives"].as_array().unwrap();
    assert!(alternatives
        .iter()
        .any(|a| a["body"]["id"] == id && a["body"]["append"]["type"] == "progress"));
    assert!(alternatives
        .iter()
        .any(|a| a["body"]["id"] == id && a["body"]["append"]["type"] == "report"));
    let detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &worker)
        .await;
    assert_eq!(detail["task"]["todos"], json!(["material", "execute"]));
    // Reply material, then continue execution on the same task.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": id, "append": { "type": "material", "text": "日志已附", "replyTo": request_id } })),
    )
    .await;
    let after_reply = f.agent_get("/api/agent/next", &worker).await;
    assert_eq!(after_reply["tasks"][0]["todos"], json!(["execute"]));
    assert_eq!(
        after_reply["nextAction"]["body"]["append"]["type"],
        "progress"
    );

    // Source only answers targeted requests and never receives execute.
    let source_request = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": id, "append": { "type": "request", "text": "请查台账", "target": "source-1" } })),
        )
        .await["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["type"] == "request" && event["target"] == "source-1")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let source_next = f.agent_get("/api/agent/next", &source).await;
    assert_eq!(
        source_next["nextAction"]["body"]["append"]["type"],
        "material"
    );
    assert_eq!(source_next["tasks"][0]["todos"], json!(["material"]));
    let source_detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &source)
        .await;
    assert!(!source_detail["task"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a == "progress"));
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&source),
            Some(json!({ "id": id, "append": { "type": "progress", "text": "越权" } })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&source),
        Some(json!({ "id": id, "append": { "type": "material", "text": "台账已附", "replyTo": source_request } })),
    )
    .await;
    let source_after = f.agent_get("/api/agent/next", &source).await;
    assert!(source_after["nextAction"].is_null());
    assert!(source_after["instruction"]
        .as_str()
        .unwrap()
        .contains("没有分配给你的待办"));

    // Report -> review -> decision still works without any chat approval.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": id, "round": 1, "append": { "type": "progress", "text": "开始执行" } })),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": id, "round": 1, "append": { "type": "report", "text": "完成" } })),
    )
    .await;
    let review_next = f.agent_get("/api/agent/next", &reviewer).await;
    assert_eq!(
        review_next["nextAction"]["body"]["append"]["type"],
        "review"
    );
    let owner_waiting = f.agent_get("/api/agent/next", &worker).await;
    assert!(owner_waiting["nextAction"].is_null());
    assert_eq!(owner_waiting["tasks"][0]["state"], "waiting_review");
    assert_eq!(owner_waiting["waiting"][0]["reason"], "review");
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&reviewer),
        Some(json!({ "id": id, "round": 1, "append": { "type": "review", "verdict": "approve", "text": "通过" } })),
    )
    .await;
    let decide_next = f.agent_get("/api/agent/next", &decision).await;
    assert_eq!(
        decide_next["nextAction"]["body"]["append"]["type"],
        "decision"
    );
    assert_eq!(decide_next["tasks"][0]["todo"], "decide");
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&decision),
        Some(json!({ "id": id, "round": 1, "append": { "type": "decision", "verdict": "accept", "text": "验收" } })),
    )
    .await;
    let done = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &worker)
        .await;
    assert_eq!(done["task"]["status"], "done");
    assert_eq!(done["task"]["state"], "done");
}

#[tokio::test]
async fn collab_doc_splits_by_mode() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "文档分流",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let doc = f.ok(Method::GET, "/agent/doc", Some(&worker), None).await;
    let doc = doc.as_str().unwrap();
    for key in [
        "普通协作",
        "dependsOn",
        "todos",
        "waiting",
        "progress",
        "不需要",
        "take",
        "不会启动模型",
        "/api/agent/tasks/update",
    ] {
        assert!(doc.contains(key), "missing {key}");
    }
    assert!(!doc.contains("POST /api/agent/action"));
    assert!(!doc.contains("save_progress"));
    let anonymous = f.ok(Method::GET, "/agent/doc", None, None).await;
    let anonymous = anonymous.as_str().unwrap();
    assert!(anonymous.contains("普通协作") && anonymous.contains("dependsOn"));
    assert!(anonymous.contains("POST /api/agent/action"));
}
