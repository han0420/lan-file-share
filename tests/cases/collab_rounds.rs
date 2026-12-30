use super::*;

async fn upload_task_file(
    f: &Fixture,
    token: &str,
    task_id: &str,
    name: &str,
    content: &[u8],
) -> Value {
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

fn compare_item<'a>(comparison: &'a Value, id: &str) -> &'a Value {
    comparison["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("missing comparison item {id} in {comparison}"))
}

async fn post_update(f: &Fixture, token: &str, body: Value) -> Value {
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(token),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn collab_round_compare_traceable_items_attachments_and_legacy_compatibility() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "轮次对照协作",
            json!({ "mode": "collab", "reviewers": 1, "workers": 1, "sources": 1 }),
        )
        .await;
    let work_id = work["id"].as_str().unwrap();
    let (decision, _) = f.join(&work, "decision", "决策者").await;
    let (worker, _) = f.join(&work, "worker-1", "执行者").await;
    let (reviewer, _) = f.join(&work, "reviewer-1", "评审者").await;
    let (source, _) = f.join(&work, "source-1", "资料员").await;

    // Structured checklist task with three rounds, repeated returns and evidence versions.
    let created = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "三轮轮次对照",
                "detail": "轮次对照与附件版本",
                "owner": "worker-1",
                "reviewers": ["reviewer-1"],
                "checklist": {"items": [
                    {"id":"I1","title":"资料更新","criterion":"更新同名附件"},
                    {"id":"I2","title":"沿用通过","criterion":"首轮通过后沿用"},
                    {"id":"I3","title":"未回应项","criterion":"补充说明"},
                    {"id":"I4","title":"内容复用","criterion":"不同名相同内容可追溯"},
                    {"id":"I5","title":"证据待核","criterion":"回应必须有证据"}
                ]}
            })),
        )
        .await["task"]
        .clone();
    let task_id = created["id"].as_str().unwrap().to_string();

    // Round 1.
    let progress1 = post_update(
        &f,
        &worker,
        json!({"id": task_id, "round": 1, "append": {"type":"progress","text":"第一轮开工"}}),
    )
    .await;
    let progress1_id = progress1["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|event| event["type"] == "progress")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let report_v1 = upload_task_file(&f, &worker, &task_id, "report.txt", b"version one").await;
    assert_eq!(report_v1["name"], "report.txt");
    assert_eq!(report_v1["sourceName"], "report.txt");
    assert_eq!(report_v1["serverRenamed"], false);
    let proof = upload_task_file(&f, &worker, &task_id, "proof.txt", b"same proof bytes").await;
    assert_eq!(proof["name"], "proof.txt");
    let stable = upload_task_file(&f, &worker, &task_id, "stable.txt", b"stable evidence").await;
    post_update(
        &f,
        &worker,
        json!({
            "id": task_id, "round": 1,
            "append": {"type":"report","text":"第1轮报告：初版交付","items":[
                {"itemId":"I1","response":"初版资料","evidence":[{"type":"file","name":"report.txt","sha256":report_v1["sha256"]}]},
                {"itemId":"I2","response":"稳定项完成","evidence":[{"type":"file","name":"stable.txt","sha256":stable["sha256"]}]},
                {"itemId":"I3","response":"初版说明","evidence":[{"type":"event","eventId":progress1_id}]},
                {"itemId":"I4","response":"初版复核","evidence":[{"type":"file","name":"proof.txt","sha256":proof["sha256"]}]},
                {"itemId":"I5","response":"初版证据","evidence":[{"type":"report"}]}
            ]}
        }),
    )
    .await;
    post_update(
        &f,
        &reviewer,
        json!({"id": task_id, "round": 1, "append": {"type":"review","verdict":"approve","text":"第1轮评审","items":[
            {"itemId":"I1","comment":"初版资料可读"}
        ]}}),
    )
    .await;
    post_update(
        &f,
        &decision,
        json!({"id": task_id, "round": 1, "append": {"type":"decision","verdict":"revise","text":"第1轮退回修改","items":[
            {"itemId":"I1","verdict":"revise","reason":"一轮补充资料"},
            {"itemId":"I2","verdict":"pass","reason":"一轮通过沿用"},
            {"itemId":"I3","verdict":"revise","reason":"一轮补充说明"},
            {"itemId":"I4","verdict":"revise","reason":"一轮复核说明"},
            {"itemId":"I5","verdict":"revise","reason":"一轮证据不足"}
        ]}}),
    )
    .await;

    // Round 2: same-name report upload is server-renamed; evidence keeps sourceName.
    let report_v2 = upload_task_file(&f, &worker, &task_id, "report.txt", b"version two").await;
    assert_eq!(report_v2["name"], "report (2).txt");
    assert_eq!(report_v2["sourceName"], "report.txt");
    assert_eq!(report_v2["serverRenamed"], true);
    assert_ne!(report_v2["sha256"], report_v1["sha256"]);
    post_update(
        &f,
        &worker,
        json!({"id": task_id, "round": 2, "append": {"type":"progress","text":"第二轮开工"}}),
    )
    .await;
    post_update(
        &f,
        &worker,
        json!({
            "id": task_id, "round": 2,
            "append": {"type":"report","text":"第2轮报告：更新同名附件","items":[
                {"itemId":"I1","response":"更新第2版报告","evidence":[{"type":"file","name":"report (2).txt","sha256":report_v2["sha256"]}]},
                {"itemId":"I3","response":"第2轮说明","evidence":[{"type":"file","name":"proof.txt","sha256":proof["sha256"]}]},
                {"itemId":"I4","response":"第2轮复核","evidence":[{"type":"file","name":"proof.txt","sha256":proof["sha256"]}]},
                {"itemId":"I5","response":"第2轮证据","evidence":[{"type":"file","name":"proof.txt","sha256":proof["sha256"]}]}
            ]}
        }),
    )
    .await;
    post_update(
        &f,
        &reviewer,
        json!({"id": task_id, "round": 2, "append": {"type":"review","verdict":"changes","text":"第2轮评审要求修改","items":[
            {"itemId":"I1","comment":"请更新同名报告版本"},
            {"itemId":"I3","comment":"请补充未回应说明"}
        ]}}),
    )
    .await;
    post_update(
        &f,
        &decision,
        json!({"id": task_id, "round": 2, "append": {"type":"decision","verdict":"revise","text":"第2轮退回意见","items":[
            {"itemId":"I1","verdict":"revise","reason":"二轮退回：请更新同名报告"},
            {"itemId":"I3","verdict":"revise","reason":"二轮退回：缺补充说明"},
            {"itemId":"I4","verdict":"revise","reason":"二轮退回：需复核内容"},
            {"itemId":"I5","verdict":"revise","reason":"二轮退回：证据不足"}
        ]}}),
    )
    .await;

    // Round 3: same requested name renamed by server again; different name with same content; missing evidence; unresponded.
    let report_v3 = upload_task_file(&f, &worker, &task_id, "report.txt", b"version three").await;
    assert_eq!(report_v3["name"], "report (3).txt");
    assert_eq!(report_v3["sourceName"], "report.txt");
    assert_eq!(report_v3["serverRenamed"], true);
    assert_ne!(report_v3["sha256"], report_v2["sha256"]);
    let copy_proof = upload_task_file(
        &f,
        &worker,
        &task_id,
        "copy-of-proof.txt",
        b"same proof bytes",
    )
    .await;
    assert_eq!(copy_proof["name"], "copy-of-proof.txt");
    assert_eq!(copy_proof["sha256"], proof["sha256"]);
    assert_ne!(copy_proof["name"], proof["name"]);
    let new_note = upload_task_file(&f, &worker, &task_id, "new-note.txt", b"new attachment").await;
    post_update(
        &f,
        &worker,
        json!({"id": task_id, "round": 3, "append": {"type":"progress","text":"第三轮复审准备"}}),
    )
    .await;
    post_update(
        &f,
        &worker,
        json!({
            "id": task_id, "round": 3,
            "append": {"type":"report","text":"第3轮报告：本轮结果","items":[
                {"itemId":"I1","response":"已更新同名报告第3版","evidence":[{"type":"file","name":"report (3).txt","sha256":report_v3["sha256"]}]},
                {"itemId":"I4","response":"已复用相同内容并补新附件","evidence":[
                    {"type":"file","name":"copy-of-proof.txt","sha256":copy_proof["sha256"]},
                    {"type":"file","name":"new-note.txt","sha256":new_note["sha256"]}
                ]},
                {"itemId":"I5","response":"本轮仅文字回应，无证据"}
            ]}
        }),
    )
    .await;
    post_update(
        &f,
        &reviewer,
        json!({"id": task_id, "round": 3, "append": {"type":"review","verdict":"approve","text":"第3轮复审完成","items":[
            {"itemId":"I1","comment":"复审：新版本可核验"},
            {"itemId":"I3","comment":"复审：仍未回应"},
            {"itemId":"I4","comment":"复审：同名内容复用可追溯"}
        ]}}),
    )
    .await;

    // No mutation from comparison, and original timeline/checklist stays identical.
    let detail_before = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &decision)
        .await;
    assert_eq!(detail_before["task"]["round"], 3);
    assert_eq!(detail_before["task"]["status"], "decision");

    // Default comparison is adjacent previous -> current round.
    let comparison = f
        .agent_get(&format!("/api/agent/tasks/compare?id={task_id}"), &worker)
        .await;
    assert_eq!(comparison["taskId"], task_id);
    assert_eq!(comparison["fromRound"], 2);
    assert_eq!(comparison["toRound"], 3);
    assert_eq!(comparison["state"]["singleRound"], false);
    assert_eq!(comparison["state"]["adjacent"], true);
    assert_eq!(comparison["state"]["toIsCurrent"], true);
    assert_eq!(comparison["state"]["historical"], false);
    assert_eq!(comparison["state"]["repeatedReturns"], true);
    assert_eq!(comparison["returns"]["count"], 2);
    assert_eq!(comparison["structure"]["kind"], "checklist");
    assert_eq!(comparison["structure"]["unlinked"], false);
    assert_eq!(comparison["readOnly"], true);
    assert_eq!(comparison["doesNotProduceDecision"], true);
    assert_eq!(comparison["systemDecision"], Value::Null);
    assert_eq!(comparison["state"]["noAttachments"], false);
    assert_eq!(comparison["attachments"]["state"], "missing");

    // I1: responded with same-name updated attachment renamed by server, sourceName association.
    let i1 = compare_item(&comparison, "I1");
    assert_eq!(i1["comparisonStatus"], "responded");
    assert_eq!(i1["statusLabel"], "已回应");
    assert_eq!(i1["previousReturned"], true);
    assert_eq!(i1["previous"]["returnFeedback"]["returned"], true);
    let i1_reasons = i1["previous"]["returnFeedback"]["reasons"]
        .as_array()
        .unwrap();
    assert!(i1_reasons.iter().any(|reason| {
        reason["source"] == "decision" && reason["text"] == "二轮退回：请更新同名报告"
    }));
    assert!(i1_reasons.iter().any(|reason| {
        reason["source"] == "review" && reason["text"] == "请更新同名报告版本"
    }));
    assert_eq!(i1["previous"]["decision"]["verdict"], "revise");
    assert_eq!(
        i1["previous"]["decision"]["reason"],
        "二轮退回：请更新同名报告"
    );
    assert_eq!(i1["current"]["response"]["text"], "已更新同名报告第3版");
    assert_eq!(i1["current"]["response"]["round"], 3);
    assert_eq!(i1["current"]["evidenceStatus"], "verified");
    assert_eq!(
        i1["attachments"]["sameNameChanged"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let changed = &i1["attachments"]["sameNameChanged"][0];
    assert_eq!(changed["change"], "same_name_changed");
    assert_eq!(changed["relation"], "same_source_content_changed");
    assert_eq!(changed["name"], "report (3).txt");
    assert_eq!(changed["serverName"], "report (3).txt");
    assert_eq!(changed["sourceName"], "report.txt");
    assert_eq!(changed["serverRenamed"], true);
    assert_eq!(changed["nameBasis"], "source_name");
    assert_eq!(changed["sha256"], report_v3["sha256"]);
    assert_eq!(changed["matched"]["name"], "report (2).txt");
    assert_eq!(changed["matched"]["sourceName"], "report.txt");
    assert_eq!(changed["matched"]["sha256"], report_v2["sha256"]);
    assert!(changed["downloadUrl"]
        .as_str()
        .unwrap()
        .contains("/api/agent/files/download?"));
    assert_eq!(i1["current"]["decision"], Value::Null);
    assert_eq!(i1["verification"]["systemDecision"], Value::Null);
    assert_eq!(
        i1["originalReport"]["eventId"],
        i1["current"]["response"]["eventId"]
    );
    assert_eq!(i1["originalReport"]["type"], "report");
    assert_eq!(i1["originalReport"]["exists"], true);
    assert!(i1["verification"]["reviewComments"]
        .as_array()
        .unwrap()
        .iter()
        .any(|comment| comment["comment"] == "复审：新版本可核验"));

    // I2: carried passed from round 1 with original decision/report source.
    let i2 = compare_item(&comparison, "I2");
    assert_eq!(i2["comparisonStatus"], "carried_passed");
    assert_eq!(i2["statusLabel"], "沿用通过");
    assert_eq!(i2["carried"], true);
    assert_eq!(i2["carriedFromRound"], 1);
    assert_eq!(i2["current"]["carried"], true);
    assert_eq!(i2["current"]["carriedFromRound"], 1);
    assert_eq!(i2["current"]["decision"]["verdict"], "pass");
    assert_eq!(i2["current"]["decision"]["round"], 1);
    assert_eq!(
        i2["current"]["response"]["eventId"],
        detail_before["task"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["round"] == 1
                && event["type"] == "report"
                && event["text"] == "第1轮报告：初版交付")
            .unwrap()["id"]
    );
    assert_eq!(
        i2["attachments"]["sameContent"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        i2["attachments"]["sameContent"][0]["relation"],
        "same_source_same_content"
    );

    // I3: previous round returned, current round no response -> explicitly unresponded.
    let i3 = compare_item(&comparison, "I3");
    assert_eq!(i3["comparisonStatus"], "unresponded");
    assert_eq!(i3["statusLabel"], "未回应");
    assert_eq!(i3["previousReturned"], true);
    assert_eq!(i3["current"]["response"], Value::Null);
    assert_eq!(i3["evidenceMissing"], true);
    assert_eq!(i3["attachments"]["evidenceMissing"], true);
    assert_eq!(i3["attachments"]["missingReason"], "本轮未回应，无有效证据");
    assert_eq!(i3["previous"]["decision"]["reason"], "二轮退回：缺补充说明");

    // I4: different-name same-content evidence plus a new attachment.
    let i4 = compare_item(&comparison, "I4");
    assert_eq!(i4["comparisonStatus"], "responded");
    assert_eq!(i4["statusLabel"], "已回应");
    let different = i4["attachments"]["differentNameSameContent"]
        .as_array()
        .unwrap();
    assert_eq!(different.len(), 1);
    assert_eq!(different[0]["relation"], "different_name_same_content");
    assert_eq!(different[0]["name"], "copy-of-proof.txt");
    assert_eq!(different[0]["sha256"], proof["sha256"]);
    assert_eq!(different[0]["matched"]["name"], "proof.txt");
    assert_eq!(different[0]["matched"]["sha256"], proof["sha256"]);
    assert_eq!(i4["attachments"]["new"].as_array().unwrap().len(), 1);
    assert_eq!(i4["attachments"]["new"][0]["name"], "new-note.txt");
    assert_eq!(i4["attachments"]["new"][0]["change"], "new");

    // I5: responded but no evidence -> needs verification, never a system verdict.
    let i5 = compare_item(&comparison, "I5");
    assert_eq!(i5["comparisonStatus"], "needs_verification");
    assert_eq!(i5["statusLabel"], "待核实");
    assert_eq!(i5["current"]["response"]["text"], "本轮仅文字回应，无证据");
    assert_eq!(
        i5["current"]["response"]["evidenceSummary"]["state"],
        "none"
    );
    assert_eq!(i5["attachments"]["evidenceMissing"], true);
    assert_eq!(i5["attachments"]["missingReason"], "本轮回应未附证据");
    assert!(i5["statusReason"].as_str().unwrap().contains("待核实"));
    assert_eq!(i5["verification"]["decision"], Value::Null);

    // Global attachment summary and authorized task file entries.
    assert_eq!(
        comparison["attachments"]["new"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        comparison["attachments"]["sameNameChanged"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        comparison["attachments"]["differentNameSameContent"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let missing_items = comparison["attachments"]["missingEvidenceItems"]
        .as_array()
        .unwrap();
    assert!(missing_items.iter().any(|item| item["itemId"] == "I3"));
    assert!(missing_items.iter().any(|item| item["itemId"] == "I5"));
    let file_list = comparison["files"].as_array().unwrap();
    let report3_entry = file_list
        .iter()
        .find(|file| file["name"] == "report (3).txt")
        .expect("report v3 present");
    assert_eq!(report3_entry["sourceName"], "report.txt");
    assert_eq!(report3_entry["serverRenamed"], true);
    assert_eq!(report3_entry["roundLinked"], true);
    assert_eq!(report3_entry["linkedRounds"], json!([3]));
    assert!(report3_entry["evidenceLinks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|link| link["itemId"] == "I1" && link["round"] == 3));
    assert!(report3_entry["downloadUrl"]
        .as_str()
        .unwrap()
        .contains("/api/agent/files/download?"));

    // Signed download still validates: valid link downloads bytes, tampered link fails.
    let sign_url = report3_entry["downloadUrl"].as_str().unwrap().to_string();
    let download = f
        .client
        .get(format!("{}{}", f.base, sign_url))
        .send()
        .await
        .unwrap();
    assert!(download.status().is_success());
    assert_eq!(download.bytes().await.unwrap().as_ref(), b"version three");
    let tampered = sign_url.replace("sig=", "sig=0");
    let denied = f
        .client
        .get(format!("{}{}", f.base, tampered))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    // Raw original records preserve both rounds and original wording.
    let raw_prev = comparison["rawRounds"]["previous"]["events"]
        .as_array()
        .unwrap();
    let raw_curr = comparison["rawRounds"]["current"]["events"]
        .as_array()
        .unwrap();
    assert!(raw_prev
        .iter()
        .any(|event| event["type"] == "decision" && event["text"] == "第2轮退回意见"));
    assert!(raw_prev
        .iter()
        .any(|event| event["type"] == "review" && event["text"] == "第2轮评审要求修改"));
    assert!(raw_curr
        .iter()
        .any(|event| event["type"] == "report" && event["text"] == "第3轮报告：本轮结果"));
    assert!(raw_curr
        .iter()
        .any(|event| event["type"] == "review" && event["text"] == "第3轮复审完成"));
    assert!(comparison["originalRecords"]
        .as_array()
        .unwrap()
        .iter()
        .all(|event| event["exists"] == true));
    assert_eq!(
        comparison["links"]["files"],
        format!("/api/agent/files?taskId={task_id}")
    );
    assert_eq!(
        comparison["links"]["task"],
        format!("/api/agent/tasks?id={task_id}")
    );

    // Historical non-adjacent comparison 1 -> 3 is selectable and read-only.
    let historical = f
        .agent_get(
            &format!("/api/agent/tasks/compare?id={task_id}&fromRound=1&toRound=3"),
            &worker,
        )
        .await;
    assert_eq!(historical["fromRound"], 1);
    assert_eq!(historical["toRound"], 3);
    assert_eq!(historical["state"]["adjacent"], false);
    assert_eq!(historical["state"]["historical"], true);
    assert_eq!(historical["state"]["singleRound"], false);
    assert_eq!(historical["items"].as_array().unwrap().len(), 5);
    assert_eq!(
        compare_item(&historical, "I1")["previous"]["decision"]["round"],
        1
    );
    assert!(historical["state"]["notices"]
        .as_array()
        .unwrap()
        .iter()
        .any(|notice| notice.as_str().unwrap().contains("历史")));

    // Only-adjacent selection 1 -> 2 is also available.
    let round12 = f
        .agent_get(
            &format!("/api/agent/tasks/compare?id={task_id}&fromRound=1&toRound=2"),
            &reviewer,
        )
        .await;
    assert_eq!(round12["fromRound"], 1);
    assert_eq!(round12["toRound"], 2);
    assert_eq!(
        compare_item(&round12, "I1")["comparisonStatus"],
        "responded"
    );
    assert_eq!(
        compare_item(&round12, "I2")["comparisonStatus"],
        "carried_passed"
    );

    // Invalid selections and unknown task do not leak or mutate.
    for path in [
        format!("/api/agent/tasks/compare?id={task_id}&fromRound=3&toRound=2"),
        format!("/api/agent/tasks/compare?id={task_id}&fromRound=9"),
        format!("/api/agent/tasks/compare?id={task_id}&fromRound=x"),
        "/api/agent/tasks/compare".to_string(),
    ] {
        let (status, value) = f.request(Method::GET, &path, Some(&worker), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} -> {value}");
    }
    let (status, _) = f
        .request(
            Method::GET,
            "/api/agent/tasks/compare?id=missing-task",
            Some(&worker),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Source seat is an authorized Work member and may read the comparison.
    let _source_comparison = f
        .agent_get(&format!("/api/agent/tasks/compare?id={task_id}"), &source)
        .await;

    // GET comparison made no changes to timeline, checklist, or files.
    let detail_after = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &decision)
        .await;
    assert_eq!(
        detail_after["task"]["events"],
        detail_before["task"]["events"]
    );
    assert_eq!(
        detail_after["task"]["checklist"],
        detail_before["task"]["checklist"]
    );
    assert_eq!(
        detail_after["task"]["eventCount"],
        detail_before["task"]["eventCount"]
    );
    assert_eq!(
        detail_after["task"]["round"],
        detail_before["task"]["round"]
    );
    assert_eq!(
        detail_after["task"]["status"],
        detail_before["task"]["status"]
    );

    // Legacy unstructured task: raw per-round text, unlinked, no keyword guessing.
    let legacy = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "旧任务无清单",
                "detail": "无法结构化关联",
                "owner": "worker-1",
                "reviewers": ["reviewer-1"]
            })),
        )
        .await["task"]
        .clone();
    let legacy_id = legacy["id"].as_str().unwrap().to_string();
    let legacy_file =
        upload_task_file(&f, &worker, &legacy_id, "legacy.txt", b"legacy bytes").await;
    assert_eq!(legacy_file["sourceName"], "legacy.txt");
    post_update(
        &f,
        &worker,
        json!({"id": legacy_id, "round": 1, "append": {"type":"report","text":"第1轮原文：已修复问题"}}),
    )
    .await;
    post_update(
        &f,
        &reviewer,
        json!({"id": legacy_id, "round": 1, "append": {"type":"review","verdict":"changes","text":"第1轮评审：仍需修改"}}),
    )
    .await;
    post_update(
        &f,
        &decision,
        json!({"id": legacy_id, "round": 1, "append": {"type":"decision","verdict":"revise","text":"第1轮退回：未修复，请补充"}}),
    )
    .await;
    post_update(
        &f,
        &worker,
        json!({"id": legacy_id, "round": 2, "append": {"type":"report","text":"第2轮原文：已按关键词修复完成"}}),
    )
    .await;
    let legacy_compare = f
        .agent_get(&format!("/api/agent/tasks/compare?id={legacy_id}"), &worker)
        .await;
    assert_eq!(legacy_compare["fromRound"], 1);
    assert_eq!(legacy_compare["toRound"], 2);
    assert_eq!(legacy_compare["structure"]["kind"], "legacy_unstructured");
    assert_eq!(legacy_compare["structure"]["unlinked"], true);
    assert_eq!(legacy_compare["structure"]["linked"], false);
    assert_eq!(legacy_compare["unlinked"], true);
    assert_eq!(legacy_compare["state"]["legacyUnstructured"], true);
    assert_eq!(legacy_compare["items"], json!([]));
    assert_eq!(legacy_compare["returns"]["count"], 1);
    assert!(legacy_compare["rawRounds"]["previous"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["text"] == "第1轮原文：已修复问题"));
    assert!(legacy_compare["rawRounds"]["previous"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["text"] == "第1轮退回：未修复，请补充"));
    assert!(legacy_compare["rawRounds"]["current"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["text"] == "第2轮原文：已按关键词修复完成"));
    assert_eq!(legacy_compare["attachments"]["state"], "none");
    assert_eq!(legacy_compare["attachments"]["hasAttachments"], false);
    assert_eq!(legacy_compare["state"]["noAttachments"], true);
    assert_eq!(legacy_compare["state"]["noTaskFiles"], false);
    let legacy_files = legacy_compare["files"].as_array().unwrap();
    assert_eq!(legacy_files.len(), 1);
    assert_eq!(legacy_files[0]["name"], "legacy.txt");
    assert_eq!(legacy_files[0]["roundLinked"], false);
    assert_eq!(legacy_files[0]["roundAssociation"], "unlinked");
    assert!(legacy_files[0]["downloadUrl"]
        .as_str()
        .unwrap()
        .contains("sig="));
    assert!(legacy_compare["state"]["notices"]
        .as_array()
        .unwrap()
        .iter()
        .any(|notice| notice.as_str().unwrap().contains("不根据关键词推断")));

    // Single-round, no-attachment structured task: explicit single-round and no-file states.
    let single = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "单轮无附件",
                "owner": "worker-1",
                "reviewers": [],
                "checklist": {"items": [{"id":"S1","title":"单条","criterion":"报告正文证据"}]}
            })),
        )
        .await["task"]
        .clone();
    let single_id = single["id"].as_str().unwrap().to_string();
    post_update(
        &f,
        &worker,
        json!({"id": single_id, "round": 1, "append": {"type":"report","text":"唯一轮报告","items":[
            {"itemId":"S1","response":"报告正文完成","evidence":[{"type":"report"}]}
        ]}}),
    )
    .await;
    let single_compare = f
        .agent_get(&format!("/api/agent/tasks/compare?id={single_id}"), &worker)
        .await;
    assert_eq!(single_compare["fromRound"], 1);
    assert_eq!(single_compare["toRound"], 1);
    assert_eq!(single_compare["state"]["singleRound"], true);
    assert_eq!(single_compare["state"]["adjacent"], false);
    assert_eq!(single_compare["state"]["noAttachments"], true);
    assert_eq!(single_compare["state"]["noTaskFiles"], true);
    assert_eq!(single_compare["attachments"]["state"], "none");
    assert_eq!(single_compare["attachments"]["taskFileCount"], 0);
    let s1 = compare_item(&single_compare, "S1");
    assert_eq!(s1["comparisonStatus"], "responded");
    assert_eq!(s1["previous"]["singleRound"], true);
    assert_eq!(s1["previous"]["exists"], false);
    assert_eq!(
        s1["current"]["response"]["evidenceSummary"]["state"],
        "verified"
    );
    assert!(single_compare["state"]["notices"]
        .as_array()
        .unwrap()
        .iter()
        .any(|notice| notice.as_str().unwrap().contains("没有可对照的上一轮")));
    assert!(single_compare["state"]["notices"]
        .as_array()
        .unwrap()
        .iter()
        .any(|notice| notice.as_str().unwrap().contains("无附件")));

    // Evidence file deletion is surfaced as missing evidence without changing old records.
    let missing_task = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({
                "title": "证据缺失对照",
                "owner": "worker-1",
                "reviewers": [],
                "checklist": {"items": [{"id":"M1","title":"文件证据","criterion":"文件存在"}]}
            })),
        )
        .await["task"]
        .clone();
    let missing_id = missing_task["id"].as_str().unwrap().to_string();
    let gone = upload_task_file(&f, &worker, &missing_id, "gone.txt", b"temporary").await;
    post_update(
        &f,
        &worker,
        json!({"id": missing_id, "round": 1, "append": {"type":"report","text":"含临时证据","items":[
            {"itemId":"M1","response":"文件已提交","evidence":[{"type":"file","name":"gone.txt","sha256":gone["sha256"]}]}
        ]}}),
    )
    .await;
    let before_delete = f
        .agent_get(
            &format!("/api/agent/tasks/compare?id={missing_id}"),
            &worker,
        )
        .await;
    assert_eq!(
        compare_item(&before_delete, "M1")["comparisonStatus"],
        "responded"
    );
    f.ok(
        Method::DELETE,
        &format!("/api/agent/files?name=gone.txt&workId={work_id}"),
        Some(&f.admin),
        None,
    )
    .await;
    let after_delete = f
        .agent_get(
            &format!("/api/agent/tasks/compare?id={missing_id}"),
            &worker,
        )
        .await;
    let m1 = compare_item(&after_delete, "M1");
    assert_eq!(m1["comparisonStatus"], "needs_verification");
    assert_eq!(m1["statusLabel"], "待核实");
    assert_eq!(
        m1["current"]["response"]["evidenceSummary"]["state"],
        "missing"
    );
    assert_eq!(m1["attachments"]["missing"].as_array().unwrap().len(), 1);
    assert_eq!(m1["attachments"]["missing"][0]["change"], "missing");
    assert_eq!(
        m1["attachments"]["missing"][0]["reason"],
        "file_missing_or_version_changed"
    );
    assert_eq!(m1["attachments"]["missing"][0]["missing"], true);
    assert_eq!(m1["attachments"]["missing"][0]["downloadUrl"], Value::Null);
    assert_eq!(after_delete["attachments"]["state"], "missing");
    assert_eq!(
        after_delete["attachments"]["missing"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Archived work: comparison stays readable/read-only with explicit archived state.
    f.ok(
        Method::POST,
        &format!("/api/agent/works/update?workId={work_id}"),
        Some(&f.admin),
        Some(json!({"archived": true})),
    )
    .await;
    let archived_compare = f
        .agent_get(&format!("/api/agent/tasks/compare?id={task_id}"), &decision)
        .await;
    assert_eq!(archived_compare["state"]["archived"], true);
    assert_eq!(archived_compare["state"]["readOnly"], true);
    assert_eq!(archived_compare["workArchived"], true);
    assert!(archived_compare["state"]["notices"]
        .as_array()
        .unwrap()
        .iter()
        .any(|notice| notice.as_str().unwrap().contains("已归档")));
    assert_eq!(
        compare_item(&archived_compare, "I1")["comparisonStatus"],
        "responded"
    );
    // Original archived records still downloadable through existing signed check.
    let archived_file = archived_compare["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["name"] == "report (3).txt")
        .unwrap();
    let archived_download = f
        .client
        .get(format!(
            "{}{}",
            f.base,
            archived_file["downloadUrl"].as_str().unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert!(archived_download.status().is_success());
}

#[tokio::test]
async fn collab_round_compare_unauthorized_isolation_and_relay_boundary() {
    let f = Fixture::new(&[]).await;
    let work_a = f
        .create_work(
            "对照隔离甲",
            json!({ "mode": "collab", "reviewers": 1, "workers": 1, "sources": 0 }),
        )
        .await;
    let work_b = f
        .create_work(
            "对照隔离乙",
            json!({ "mode": "collab", "reviewers": 1, "workers": 1, "sources": 0 }),
        )
        .await;
    let work_a_id = work_a["id"].as_str().unwrap();
    let work_b_id = work_b["id"].as_str().unwrap();
    let (decision_a, _) = f.join(&work_a, "decision", "甲决策").await;
    let (worker_a, _) = f.join(&work_a, "worker-1", "甲执行").await;
    let (worker_b, _) = f.join(&work_b, "worker-1", "乙执行").await;
    let task_a = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks?workId={work_a_id}"),
            Some(&decision_a),
            Some(json!({"title":"甲任务","owner":"worker-1","reviewers":[]})),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let task_b = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks?workId={work_b_id}"),
            Some(&f.admin),
            Some(json!({"title":"乙任务","owner":"worker-1","reviewers":[]})),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Anonymous, wrong-Work member and locked workId cannot read comparison or files.
    let (status, _) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks/compare?id={task_a}"),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, cross_value) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks/compare?id={task_a}"),
            Some(&worker_b),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{cross_value}");
    let (status, _) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks/compare?id={task_b}&workId={work_b_id}"),
            Some(&worker_a),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks/compare?id={task_b}&workId={work_a_id}"),
            Some(&f.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = f
        .request(
            Method::GET,
            "/api/agent/tasks/compare",
            Some(&worker_a),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Authorized member and admin scoped to the Work can read.
    let own = f
        .agent_get(&format!("/api/agent/tasks/compare?id={task_a}"), &worker_a)
        .await;
    assert_eq!(own["taskId"], task_a);
    assert_eq!(own["state"]["singleRound"], true);
    let admin_view = f
        .agent_get(
            &format!("/api/agent/tasks/compare?workId={work_a_id}&id={task_a}"),
            &f.admin,
        )
        .await;
    assert_eq!(admin_view["taskId"], task_a);

    // Relay Work keeps relay checklist semantics; ordinary round comparison is rejected.
    let long_work = f
        .create_work(
            "接力边界",
            json!({"mode":"long_task","workers":1,"reviewers":0,"sources":0}),
        )
        .await;
    let long_work_id = long_work["id"].as_str().unwrap();
    let long_task = long_work["longTaskId"].as_str().unwrap();
    let (status, value) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks/compare?workId={long_work_id}&id={long_task}"),
            Some(&f.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{value}");
    assert!(value["error"].as_str().unwrap().contains("普通协作任务"));

    // Existing task timeline and file permission behavior stays intact.
    let files_a = f
        .agent_get(&format!("/api/agent/files?taskId={task_a}"), &worker_a)
        .await;
    assert!(files_a["files"].is_array());
    let (status, _) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks/compare?id={task_a}&workId={work_b_id}"),
            Some(&worker_a),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let _ = post_update; // keep helper referenced if this test is compiled standalone
}
