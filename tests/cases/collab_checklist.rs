use super::*;

async fn upload_file(f: &Fixture, token: &str, task_id: &str, name: &str, content: &[u8]) -> Value {
    let response = f
        .client
        .put(format!(
            "{}/api/agent/files?name={}&taskId={}",
            f.base, name, task_id
        ))
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/octet-stream")
        .body(content.to_vec())
        .send()
        .await
        .expect("upload");
    let status = response.status();
    let value: Value = response.json().await.expect("upload json");
    assert!(status.is_success(), "upload -> {status} {value}");
    value["file"].clone()
}

fn item_view<'a>(task: &'a Value, id: &str) -> &'a Value {
    task["checklist"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("missing checklist item {id} in {task}"))
}

#[tokio::test]
async fn collab_acceptance_checklist_items_evidence_rework_and_atomic_validation() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "验收清单协作",
            json!({ "mode": "collab", "reviewers": 1, "workers": 1, "sources": 0 }),
        )
        .await;
    let (decision, _) = f.join(&work, "decision", "决策者").await;
    let (worker, _) = f.join(&work, "worker-1", "执行者").await;
    let (reviewer, _) = f.join(&work, "reviewer-1", "评审者").await;

    // Invalid checklist definitions are rejected before a task is created.
    for checklist in [
        json!([]),
        json!({"items": []}),
        json!({"items": [{"id":"A","title":"","criterion":"标准"}]}),
        json!({"items": [{"id":"A","title":"名称","criterion":""}]}),
        json!({"items": [{"id":"A","title":"名称","criterion":"标准"},{"id":"A","title":"名称2","criterion":"标准2"}]}),
    ] {
        let (status, value) = f
            .request(
                Method::POST,
                "/api/agent/tasks",
                Some(&decision),
                Some(json!({"title":"坏清单","owner":"worker-1","reviewers":[],"checklist":checklist})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
    }
    let list_before = f.agent_get("/api/agent/tasks", &decision).await;
    assert_eq!(list_before["tasks"].as_array().unwrap().len(), 0);

    let created = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "五项验收任务",
                "detail": "逐项验收与证据保留",
                "owner": "worker-1",
                "reviewers": ["reviewer-1"],
                "checklist": {"items": [
                    {"id":"I1","title":"资料一","criterion":"资料一完整且可下载"},
                    {"id":"I2","title":"过程记录","criterion":"有本轮事件证据"},
                    {"id":"I3","title":"报告说明","criterion":"报告正文覆盖结论"},
                    {"id":"I4","title":"复核表","criterion":"复核表数值一致"},
                    {"id":"I5","title":"最终确认","criterion":"确认项已完成"}
                ]}
            })),
        )
        .await["task"]
        .clone();
    let task_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["checklist"]["total"], 5);
    assert_eq!(created["checklist"]["completed"], 0);
    assert_eq!(created["checklist"]["remaining"], 5);
    for id in ["I1", "I2", "I3", "I4", "I5"] {
        let item = item_view(&created, id);
        assert_eq!(item["status"], "pending");
        assert!(item["required"] == true);
        assert_eq!(item["standardVersion"], 1);
        assert!(!item["criterion"].as_str().unwrap().is_empty());
    }
    // Detail/list/next expose the same checklist states.
    let detail = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &worker)
        .await;
    assert_eq!(detail["task"]["checklist"]["total"], 5);
    let list = f.agent_get("/api/agent/tasks", &worker).await;
    let listed = list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == task_id)
        .unwrap();
    assert_eq!(listed["checklist"]["items"].as_array().unwrap().len(), 5);
    let prompt = f
        .agent_get(&format!("/agent/doc?taskId={task_id}"), &worker)
        .await;
    let prompt = prompt.as_str().unwrap();
    assert!(prompt.contains("## 验收清单"));
    assert!(prompt.contains("I1") && prompt.contains("资料一完整且可下载"));

    // Worker starts and uploads a task-bound file.
    let started = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(
                json!({"id": task_id, "round": 1, "append": {"type":"progress","text":"开始执行"}}),
            ),
        )
        .await;
    let progress_event = started["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|event| event["type"] == "progress")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let file_v1 = upload_file(&f, &worker, &task_id, "report.txt", b"version one").await;
    let file_v1_name = file_v1["name"].as_str().unwrap().to_string();
    let file_v1_sha = file_v1["sha256"].as_str().unwrap().to_string();
    assert_eq!(file_v1_name, "report.txt");

    // Half-invalid report must be fully rejected (no event, no partial checklist state).
    let before_bad = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &worker)
        .await["task"]
        .clone();
    let bad_report = json!({
        "id": task_id,
        "round": 1,
        "append": {
            "type": "report",
            "text": "首轮报告，含一个坏证据",
            "items": [
                {"itemId":"I1","response":"资料一完成","evidence":[{"type":"file","name":"report.txt","sha256":file_v1_sha}]},
                {"itemId":"I2","response":"事件证据","evidence":[{"type":"event","eventId":progress_event}]},
                {"itemId":"I3","response":"报告说明","evidence":[{"type":"report"}]},
                {"itemId":"I4","response":"坏版本证据","evidence":[{"type":"file","name":"report.txt","sha256":"0".repeat(64)}]}
            ]
        }
    });
    let (status, value) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(bad_report),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
    let after_bad = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &worker)
        .await["task"]
        .clone();
    assert_eq!(after_bad["eventCount"], before_bad["eventCount"]);
    assert_eq!(after_bad["status"], "in_progress");
    assert_eq!(
        after_bad["checklist"]["items"],
        before_bad["checklist"]["items"]
    );

    // Wrong round / missing round / old round replay rejected.
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": task_id, "round": 2, "append": {"type":"report","text":"错轮","items":[]}})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": task_id, "append": {"type":"report","text":"缺轮","items":[
                {"itemId":"I1","response":"x","evidence":[{"type":"file","name":"report.txt","sha256":file_v1_sha}]}
            ]}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Valid round-1 report: I1-I4 have valid evidence, I5 has none (needs_evidence).
    let reported = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({
                "id": task_id,
                "round": 1,
                "append": {
                    "type": "report",
                    "text": "首轮报告",
                    "items": [
                        {"itemId":"I1","response":"资料一完成","evidence":[{"type":"file","name":"report.txt","sha256":file_v1_sha}]},
                        {"itemId":"I2","response":"事件证据","evidence":[{"type":"event","eventId":progress_event}]},
                        {"itemId":"I3","response":"报告正文说明","evidence":[{"type":"report"}]},
                        {"itemId":"I4","response":"复核表一致","evidence":[{"type":"file","name":"report.txt","sha256":file_v1_sha}]},
                        {"itemId":"I5","response":"确认项先口头说完成","evidence":[]}
                    ]
                }
            })),
        )
        .await["task"]
        .clone();
    assert_eq!(reported["status"], "review");
    assert_eq!(reported["checklist"]["completed"], 0);
    assert_eq!(reported["checklist"]["responded"], 4);
    assert_eq!(item_view(&reported, "I1")["status"], "responded");
    assert_eq!(item_view(&reported, "I5")["status"], "needs_evidence");
    assert_eq!(item_view(&reported, "I1")["evidence"][0]["type"], "file");
    assert!(item_view(&reported, "I1")["evidence"][0]["available"] == true);
    let report_event_id = reported["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|event| event["type"] == "report")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        item_view(&reported, "I3")["evidence"][0]["eventId"],
        report_event_id
    );

    // Reviewers may comment per item but cannot issue item verdicts.
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&reviewer),
            Some(json!({"id": task_id, "round": 1, "append": {
                "type":"review","verdict":"approve","text":"评审意见",
                "items":[{"itemId":"I1","comment":"资料齐全","verdict":"pass"}]
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&reviewer),
            Some(json!({"id": task_id, "round": 1, "append": {
                "type":"decision","verdict":"pass","text":"越权裁决","items":[{"itemId":"I1","verdict":"pass"}]
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let reviewed = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&reviewer),
            Some(json!({"id": task_id, "round": 1, "append": {
                "type":"review","verdict":"approve","text":"评审通过但有意见",
                "items":[{"itemId":"I1","comment":"资料一齐全"},{"itemId":"I5","comment":"缺少有效证据"}]
            }})),
        )
        .await["task"]
        .clone();
    assert_eq!(reviewed["status"], "decision");
    assert_eq!(
        item_view(&reviewed, "I1")["reviewComments"][0]["comment"],
        "资料一齐全"
    );
    assert_eq!(item_view(&reviewed, "I5")["status"], "needs_evidence");

    // Decision must give per-item conclusions and cannot pass an item without valid evidence.
    for body in [
        json!({"id": task_id, "round": 1, "append": {"type":"decision","verdict":"accept","text":"缺逐项"}}),
        json!({"id": task_id, "round": 1, "append": {"type":"decision","verdict":"accept","text":"缺一项","items":[
            {"itemId":"I1","verdict":"pass"},{"itemId":"I2","verdict":"pass"},{"itemId":"I3","verdict":"pass"},{"itemId":"I4","verdict":"pass"}
        ]}}),
        json!({"id": task_id, "round": 1, "append": {"type":"decision","verdict":"accept","text":"无证据也过","items":[
            {"itemId":"I1","verdict":"pass"},{"itemId":"I2","verdict":"pass"},{"itemId":"I3","verdict":"pass"},{"itemId":"I4","verdict":"pass"},{"itemId":"I5","verdict":"pass"}
        ]}}),
    ] {
        let (status, value) = f
            .request(
                Method::POST,
                "/api/agent/tasks/update",
                Some(&decision),
                Some(body),
            )
            .await;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::CONFLICT,
            "{status} {value}"
        );
    }
    let still_decision = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &decision)
        .await["task"]
        .clone();
    assert_eq!(still_decision["status"], "decision");
    assert_eq!(item_view(&still_decision, "I1")["decision"], Value::Null);

    // Revise round 1 with 4 pass + 1 revise: 4 carried, only I5 must be redone.
    let revised = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({"id": task_id, "round": 1, "append": {
                "type":"decision","verdict":"revise","text":"仅 I5 需重做",
                "items":[
                    {"itemId":"I1","verdict":"pass","reason":"资料齐全"},
                    {"itemId":"I2","verdict":"pass","reason":"事件有效"},
                    {"itemId":"I3","verdict":"pass","reason":"报告充分"},
                    {"itemId":"I4","verdict":"pass","reason":"复核一致"},
                    {"itemId":"I5","verdict":"revise","reason":"补交本轮有效证据"}
                ]
            }})),
        )
        .await["task"]
        .clone();
    assert_eq!(revised["status"], "in_progress");
    assert_eq!(revised["round"], 2);
    assert_eq!(revised["checklist"]["round"], 2);
    assert_eq!(revised["checklist"]["total"], 5);
    assert_eq!(revised["checklist"]["completed"], 4);
    assert_eq!(revised["checklist"]["remaining"], 1);
    for id in ["I1", "I2", "I3", "I4"] {
        let item = item_view(&revised, id);
        assert_eq!(item["status"], "passed");
        assert!(item["carried"] == true);
        assert!(item["required"] == false);
        assert_eq!(item["carriedFromRound"], 1);
        assert_eq!(item["decisionSourceRound"], 1);
        assert!(!item["decision"]["eventId"].as_str().unwrap().is_empty());
    }
    assert_eq!(
        item_view(&revised, "I1")["evidence"][0]["sha256"],
        file_v1_sha
    );
    let i5 = item_view(&revised, "I5");
    assert_eq!(i5["status"], "pending");
    assert!(i5["required"] == true);
    assert!(i5["carried"] == false);
    assert_eq!(i5["history"].as_array().unwrap().len(), 2);
    assert_eq!(i5["history"][0]["decision"]["verdict"], "revise");

    // Replaying old round payloads does not change round 2.
    let before_replay = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &worker)
        .await["task"]
        .clone();
    for body in [
        json!({"id": task_id, "round": 1, "append": {"type":"report","text":"旧轮重放","items":[
            {"itemId":"I5","response":"旧回应","evidence":[{"type":"file","name":"report.txt","sha256":file_v1_sha}]}
        ]}}),
        json!({"id": task_id, "round": 1, "append": {"type":"decision","verdict":"revise","text":"旧裁决重放","items":[
            {"itemId":"I5","verdict":"revise","reason":"旧"}
        ]}}),
    ] {
        let (status, _) = f
            .request(
                Method::POST,
                "/api/agent/tasks/update",
                Some(&decision),
                Some(body.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = f
            .request(
                Method::POST,
                "/api/agent/tasks/update",
                Some(&worker),
                Some(body),
            )
            .await;
        assert!(status == StatusCode::CONFLICT || status == StatusCode::FORBIDDEN);
    }
    let after_replay = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &worker)
        .await["task"]
        .clone();
    assert_eq!(after_replay["round"], before_replay["round"]);
    assert_eq!(after_replay["eventCount"], before_replay["eventCount"]);
    assert_eq!(after_replay["checklist"], before_replay["checklist"]);

    // Carried passed item cannot be re-reported to overwrite evidence.
    let (status, value) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": task_id, "round": 2, "append": {"type":"report","text":"试图覆盖已过项","items":[
                {"itemId":"I1","response":"新回应","evidence":[{"type":"file","name":"report.txt","sha256":file_v1_sha}]}
            ]}})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{value}");

    // Same-name content change is server-renamed; old checksum under new name is rejected.
    let file_v2 = upload_file(&f, &worker, &task_id, "report.txt", b"version two").await;
    let file_v2_name = file_v2["name"].as_str().unwrap().to_string();
    let file_v2_sha = file_v2["sha256"].as_str().unwrap().to_string();
    assert_eq!(file_v2_name, "report (2).txt");
    assert_ne!(file_v2_sha, file_v1_sha);
    let before_bad_v2 = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &worker)
        .await["task"]
        .clone();
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": task_id, "round": 2, "append": {"type":"progress","text":"第二轮开工","items":[]}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": task_id, "round": 2, "append": {"type":"report","text":"坏版本","items":[
                {"itemId":"I5","response":"补交","evidence":[{"type":"file","name":"report (2).txt","sha256":file_v1_sha}]}
            ]}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let unchanged = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &worker)
        .await["task"]
        .clone();
    assert_eq!(unchanged["eventCount"], before_bad_v2["eventCount"]);
    assert_eq!(unchanged["checklist"], before_bad_v2["checklist"]);
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({"id": task_id, "round": 2, "append": {"type":"progress","text":"第二轮开工"}})),
    )
    .await;
    let round2_report = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": task_id, "round": 2, "append": {"type":"report","text":"第二轮报告","items":[
                {"itemId":"I5","response":"补交新版证据","evidence":[{"type":"file","name":"report (2).txt","sha256":file_v2_sha}]}
            ]}})),
        )
        .await["task"]
        .clone();
    assert_eq!(round2_report["status"], "review");
    let i5 = item_view(&round2_report, "I5");
    assert_eq!(i5["status"], "responded");
    assert_eq!(i5["evidence"][0]["name"], "report (2).txt");
    assert_eq!(i5["evidence"][0]["sha256"], file_v2_sha);
    assert_eq!(
        item_view(&round2_report, "I1")["evidence"][0]["sha256"],
        file_v1_sha
    );

    // Reviewer + decision round 2: only I5 verdict needed; carried items keep round-1 source.
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&reviewer),
        Some(json!({"id": task_id, "round": 2, "append": {"type":"review","verdict":"approve","text":"二轮通过","items":[{"itemId":"I5","comment":"新版证据有效"}]}})),
    )
    .await;
    let accepted = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({"id": task_id, "round": 2, "append": {
                "type":"decision","verdict":"accept","text":"验收通过",
                "items":[{"itemId":"I5","verdict":"pass","reason":"新版证据通过"}]
            }})),
        )
        .await["task"]
        .clone();
    assert_eq!(accepted["status"], "done");
    assert_eq!(accepted["checklist"]["completed"], 5);
    assert_eq!(accepted["checklist"]["remaining"], 0);
    assert_eq!(item_view(&accepted, "I1")["decisionSourceRound"], 1);
    assert_eq!(
        item_view(&accepted, "I1")["evidence"][0]["sha256"],
        file_v1_sha
    );
    assert_eq!(item_view(&accepted, "I5")["decisionSourceRound"], 2);
    assert_eq!(
        item_view(&accepted, "I5")["evidence"][0]["sha256"],
        file_v2_sha
    );
    assert_eq!(
        item_view(&accepted, "I5")["history"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn collab_checklist_definition_edits_reopen_cancel_missing_evidence_and_isolation() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "清单维护",
            json!({ "mode": "collab", "reviewers": 0, "workers": 1, "sources": 0 }),
        )
        .await;
    let (decision, _) = f.join(&work, "decision", "决策者").await;
    let (worker, _) = f.join(&work, "worker-1", "执行者").await;

    // No checklist task keeps the old flow untouched and rejects item payloads.
    let plain = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({"title":"无清单旧流程","owner":"worker-1","reviewers":[]})),
        )
        .await["task"]
        .clone();
    assert!(plain.get("checklist").is_none() || plain["checklist"].is_null());
    let plain_id = plain["id"].as_str().unwrap().to_string();
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": plain_id, "round": 1, "append": {"type":"report","text":"无清单报告","items":[{"itemId":"X","response":"x"}]}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let plain_report = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": plain_id, "append": {"type":"report","text":"旧流程正常报告"}})),
        )
        .await["task"]
        .clone();
    assert_eq!(plain_report["status"], "decision");

    // Create a checklist task, pass one item then test standard change/cancel/reopen.
    let task = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({"title":"维护清单任务","owner":"worker-1","reviewers":[],"checklist":{"items":[
                {"id":"D1","title":"项目一","criterion":"标准一"},
                {"id":"D2","title":"项目二","criterion":"标准二"}
            ]}})),
        )
        .await["task"]
        .clone();
    let id = task["id"].as_str().unwrap().to_string();
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({"id": id, "round": 1, "append": {"type":"progress","text":"开工"}})),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(
            json!({"id": id, "round": 1, "append": {"type":"report","text":"首轮","items":[
                {"itemId":"D1","response":"完成一","evidence":[{"type":"report"}]},
                {"itemId":"D2","response":"完成二","evidence":[{"type":"report"}]}
            ]}}),
        ),
    )
    .await;
    let revised = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({"id": id, "round": 1, "append": {"type":"decision","verdict":"revise","text":"D2 退回","items":[
                {"itemId":"D1","verdict":"pass"},{"itemId":"D2","verdict":"revise","reason":"重做二"}
            ]}})),
        )
        .await["task"]
        .clone();
    assert_eq!(revised["checklist"]["completed"], 1);
    assert_eq!(revised["checklist"]["remaining"], 1);

    // Workers/reviewers cannot edit checklist definitions.
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": id, "checklist":{"items":[{"id":"D1","title":"改","criterion":"改"}]}})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Empty / duplicate / all cancelled edits are rejected atomically.
    let before = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &decision)
        .await["task"]
        .clone();
    for bad in [
        json!({"items":[{"id":"D1","title":"","criterion":"标准一"}]}),
        json!({"items":[{"id":"D1","title":"一","criterion":"标准一"},{"id":"D1","title":"重复","criterion":"标准"}]}),
        json!({"items":[]}),
        json!({"cancel":["D1","D2"]}),
    ] {
        let (status, value) = f
            .request(
                Method::POST,
                "/api/agent/tasks/update",
                Some(&decision),
                Some(json!({"id": id, "checklist": bad})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
    }
    let after_bad = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &decision)
        .await["task"]
        .clone();
    assert_eq!(after_bad["eventCount"], before["eventCount"]);
    assert_eq!(after_bad["checklist"], before["checklist"]);

    // Changing D1 criterion is a substantive change: version bump, recheck, old state kept.
    let changed = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({"id": id, "checklist":{"items":[
                {"id":"D1","title":"项目一","criterion":"标准一（修订版）","reason":"标准实质变更"},
                {"id":"D2","title":"项目二改名但标准未变","criterion":"标准二"}
            ]}})),
        )
        .await["task"]
        .clone();
    let d1 = item_view(&changed, "D1");
    assert_eq!(d1["standardVersion"], 2);
    assert_eq!(d1["criterion"], "标准一（修订版）");
    assert_eq!(d1["status"], "pending");
    assert!(d1["required"] == true);
    assert!(d1["carried"] == false);
    assert!(!d1["standardHistory"].as_array().unwrap().is_empty());
    assert_eq!(d1["standardHistory"][0]["criterion"], "标准一");
    assert_eq!(d1["standardHistory"][0]["standardVersion"], 1);
    assert_eq!(changed["checklist"]["completed"], 0);
    assert_eq!(changed["checklist"]["remaining"], 2);
    let d2 = item_view(&changed, "D2");
    assert_eq!(d2["standardVersion"], 1);
    assert_eq!(d2["title"], "项目二改名但标准未变");

    // Cancel D1 then reopen: history remains, reopen requires recheck.
    let cancelled = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({"id": id, "checklist":{"items":[
                {"id":"D1","title":"项目一","criterion":"标准一（修订版）","state":"cancelled","reason":"暂不验收"},
                {"id":"D2","title":"项目二改名但标准未变","criterion":"标准二"}
            ]}})),
        )
        .await["task"]
        .clone();
    assert_eq!(cancelled["checklist"]["total"], 1);
    assert_eq!(cancelled["checklist"]["cancelledCount"], 1);
    assert_eq!(item_view(&cancelled, "D1")["status"], "cancelled");
    assert_eq!(
        item_view(&cancelled, "D1")["history"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let reopened = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({"id": id, "checklist":{"reopen":["D1"]}})),
        )
        .await["task"]
        .clone();
    assert_eq!(reopened["checklist"]["total"], 2);
    assert_eq!(item_view(&reopened, "D1")["status"], "pending");
    assert!(item_view(&reopened, "D1")["required"] == true);

    // Missing evidence file before decision cannot pass.
    let report_with_file = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({"id": id, "round": 2, "append": {"type":"progress","text":"第二轮开工"}})),
        )
        .await["task"]
        .clone();
    let _ = report_with_file;
    let missing_file = upload_file(&f, &worker, &id, "evidence.txt", b"temporary evidence").await;
    let missing_name = missing_file["name"].as_str().unwrap().to_string();
    let missing_sha = missing_file["sha256"].as_str().unwrap().to_string();
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({"id": id, "round": 2, "append": {"type":"report","text":"第二轮报告","items":[
            {"itemId":"D1","response":"标准修订后完成","evidence":[{"type":"file","name":"evidence.txt","sha256":missing_sha}]},
            {"itemId":"D2","response":"重做完成","evidence":[{"type":"report"}]}
        ]}})),
    )
    .await;
    let admin_delete = f
        .ok(
            Method::DELETE,
            &format!(
                "/api/agent/files?name={}&workId={}",
                missing_name,
                work["id"].as_str().unwrap()
            ),
            Some(&f.admin),
            None,
        )
        .await;
    assert_eq!(admin_delete["name"], "evidence.txt");
    let before_missing_decision = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &decision)
        .await["task"]
        .clone();
    assert_eq!(
        item_view(&before_missing_decision, "D1")["evidence"][0]["missing"],
        true
    );
    let (status, value) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({"id": id, "round": 2, "append": {"type":"decision","verdict":"accept","text":"缺证据通过","items":[
                {"itemId":"D1","verdict":"pass"},{"itemId":"D2","verdict":"pass"}
            ]}})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{value}");
    let after_missing_decision = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &decision)
        .await["task"]
        .clone();
    assert_eq!(after_missing_decision["status"], "decision");
    assert_eq!(
        after_missing_decision["eventCount"],
        before_missing_decision["eventCount"]
    );

    // Archived work keeps checklist read-only and visible.
    f.ok(
        Method::POST,
        &format!(
            "/api/agent/works/update?workId={}",
            work["id"].as_str().unwrap()
        ),
        Some(&f.admin),
        Some(json!({"archived": true})),
    )
    .await;
    let archived = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &decision)
        .await["task"]
        .clone();
    assert_eq!(archived["checklist"]["total"], 2);
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({"id": id, "checklist":{"items":[{"id":"D1","title":"改","criterion":"改"}]}})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Relay work rejects the ordinary subset checklist without changing relay semantics.
    let long_work = f
        .create_work(
            "接力兼容",
            json!({"mode":"long_task","workers":1,"reviewers":0,"sources":0}),
        )
        .await;
    let long_id = long_work["id"].as_str().unwrap();
    let long_task = long_work["longTaskId"].as_str().unwrap();
    let (status, value) = f
        .request(
            Method::POST,
            &format!("/api/agent/tasks/update?workId={long_id}"),
            Some(&f.admin),
            Some(json!({"id": long_task, "checklist":{"items":[{"id":"R1","title":"x","criterion":"y"}]}})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{value}");
    let long_detail = f
        .agent_get(
            &format!("/api/agent/tasks?workId={long_id}&id={long_task}"),
            &f.admin,
        )
        .await["task"]
        .clone();
    assert!(long_detail.get("checklist").is_some());
    assert!(long_detail["checklist"].get("schema").is_none());
}
