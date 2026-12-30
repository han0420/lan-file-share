use super::*;
const NEXT: &str = "/api/agent/next";
const ACTION: &str = "/api/agent/action";
const LONG: &str = "long_task";

async fn setup(f: &Fixture) -> (Value, String, String) {
    let work = f
        .create_work(
            "断线接力",
            json!({"mode":LONG,"workers":2,"reviewers":0,"sources":0,"brief":"交付核对表"}),
        )
        .await;
    let a = f.join(&work, "worker-1", "甲").await.0;
    let b = f.join(&work, "worker-2", "乙").await.0;
    (work, a, b)
}
pub(super) fn body(view: &Value, action: &str, fill: Value) -> Value {
    let template = std::iter::once(&view["nextAction"])
        .chain(view["alternatives"].as_array().into_iter().flatten())
        .find(|v| v["body"]["action"] == action)
        .unwrap_or_else(|| panic!("未返回 {action} 模板 {view}"));
    assert_eq!(template["method"], "POST");
    assert_eq!(template["path"], ACTION);
    let mut body = template["body"].clone();
    body.as_object_mut()
        .unwrap()
        .extend(fill.as_object().unwrap().clone());
    body
}
async fn act(f: &Fixture, actor: &str, view: &Value, what: &str, fill: Value) -> Value {
    f.ok(
        Method::POST,
        ACTION,
        Some(actor),
        Some(body(view, what, fill)),
    )
    .await
}
async fn planned(f: &Fixture, a: &str) -> Value {
    let first = f.agent_get(NEXT, a).await;
    assert_eq!(first["nextAction"]["body"]["action"], "take");
    let took = act(f, a, &first, "take", json!({})).await;
    assert_eq!(took["nextAction"]["body"]["action"], "create_plan");
    let planned=act(f,a,&took,"create_plan",json!({"items":[{"title":"整理","acceptance":"共两行"},{"title":"核对","acceptance":"两行无差异"}]})).await;
    assert_eq!(planned["current"]["id"], "T01");
    planned
}
#[tokio::test]
async fn abrupt_quota_resume_without_chat_and_no_late_writes() {
    let f = Fixture::new(&[
        ("RELAY_LEASE_MS", "350"),
        ("RELAY_TAKEOVER_GRACE_MS", "0"),
        ("PRESENCE_TTL_MS", "100"),
    ])
    .await;
    let (work, a, b) = setup(&f).await;
    let summary = f.agent_get("/api/agent/tasks", &a).await;
    assert!(summary["tasks"][0]["todo"].is_null());
    let planned = planned(&f, &a).await;
    let done = act(
        &f,
        &a,
        &planned,
        "finish_item",
        json!({"result":"已有两行","evidence":"行数检查通过"}),
    )
    .await;
    let request = body(
        &done,
        "save_progress",
        json!({"result":"核对了首行","next":"核对第二行 C2","workspace":"共用目录 /work/a.csv","evidence":"首行无差异"}),
    );
    let saved = f
        .ok(Method::POST, ACTION, Some(&a), Some(request.clone()))
        .await;
    assert_eq!(saved["checklist"]["completed"], 1);
    assert_eq!(saved["status"], "in_progress");
    assert_eq!(saved["current"]["id"], "T02");
    let again = f
        .ok(Method::POST, ACTION, Some(&a), Some(request.clone()))
        .await;
    assert_eq!(again["replayed"], true);
    assert_eq!(again["version"], saved["version"]);
    let mut different = request.clone();
    different["next"] = json!("不同请求");
    assert_eq!(
        f.request(Method::POST, ACTION, Some(&a), Some(different))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert!(f.agent_get(NEXT, &b).await["nextAction"].is_null());
    tokio::time::sleep(Duration::from_millis(550)).await;
    let waiting = f.agent_get(NEXT, &b).await;
    assert_eq!(waiting["nextAction"]["body"]["action"], "take");
    assert_eq!(waiting["current"]["result"], "核对了首行");
    assert_eq!(waiting["current"]["next"], "核对第二行 C2");
    assert_eq!(waiting["current"]["workspace"], "共用目录 /work/a.csv");
    assert_eq!(waiting["current"]["acceptance"], "两行无差异");
    assert_eq!(waiting["brief"], "交付核对表");
    let resumed = act(
        &f,
        &b,
        &waiting,
        "take",
        json!({"note":"已核对工作副本，首行已完成"}),
    )
    .await;
    assert_ne!(saved["assignmentId"], resumed["assignmentId"]);
    assert_eq!(resumed["nextAction"]["body"]["action"], "save_progress");
    let late = body(
        &saved,
        "finish_item",
        json!({"result":"旧写入","evidence":"旧"}),
    );
    assert_eq!(
        f.request(Method::POST, ACTION, Some(&a), Some(late))
            .await
            .0,
        StatusCode::CONFLICT
    );
    let blocked = act(
        &f,
        &b,
        &resumed,
        "block",
        json!({"result":"缺少第二行资料","next":"请补第二行资料"}),
    )
    .await;
    assert_eq!(blocked["status"], "blocked");
    assert_eq!(blocked["current"]["status"], "blocked");
    let done = act(
        &f,
        &b,
        &blocked,
        "finish_item",
        json!({"result":"补充后比对完成","evidence":"两行都通过"}),
    )
    .await;
    assert_eq!(done["nextAction"]["body"]["action"], "finish");
    let final_result = act(
        &f,
        &b,
        &done,
        "finish",
        json!({"report":"核对表已交付，两行均一致。"}),
    )
    .await;
    assert_eq!(final_result["status"], "done");
    assert_eq!(final_result["checklist"]["completed"], 2);
    assert!(final_result["nextAction"].is_null());
    assert!(final_result["relay"]["holder"].is_null());
    let doc = f.agent_get("/agent/doc", &a).await;
    assert!(doc.as_str().unwrap().contains("核对表已交付"));
    assert!(!doc.as_str().unwrap().contains("create_plan"));
    let detail = f
        .agent_get(
            &format!(
                "/api/agent/tasks?workId={}&id={}&tail=1",
                work["id"].as_str().unwrap(),
                work["longTaskId"].as_str().unwrap()
            ),
            &f.admin,
        )
        .await;
    assert_eq!(detail["task"]["checklist"]["completed"], 2);
    assert_eq!(
        detail["task"]["checklist"]["items"][0]["evidence"],
        "行数检查通过"
    );
}

#[tokio::test]
async fn version_guards_and_legacy_routes_cannot_skip_plan_or_evidence() {
    let f = Fixture::new(&[]).await;
    let (work, a, b) = setup(&f).await;
    let id = &work["longTaskId"];
    let first = f.agent_get(NEXT, &a).await;
    let took = act(&f, &a, &first, "take", json!({})).await;
    for kind in ["progress", "report"] {
        let rejected = f
            .request(
                Method::POST,
                "/api/agent/tasks/update",
                Some(&a),
                Some(json!({"id":id,"append":{"type":kind,"text":"抢跑"}})),
            )
            .await;
        assert_eq!(rejected.0, StatusCode::CONFLICT);
        assert!(rejected.1["error"]
            .as_str()
            .unwrap()
            .contains("/api/agent/next"));
    }
    let invalid = body(
        &took,
        "create_plan",
        json!({"items":[{"title":"没有验收条件"}]}),
    );
    assert_eq!(
        f.request(Method::POST, ACTION, Some(&a), Some(invalid))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let planned = act(
        &f,
        &a,
        &took,
        "create_plan",
        json!({"items":[{"title":"唯一一步","acceptance":"通过"}]}),
    )
    .await;
    let mut premature = body(
        &planned,
        "save_progress",
        json!({"result":"错","next":"错"}),
    );
    premature["action"] = json!("finish");
    premature["report"] = json!("不能跳过验收");
    let rejected = f
        .request(Method::POST, ACTION, Some(&a), Some(premature))
        .await;
    assert_eq!(rejected.0, StatusCode::CONFLICT);
    assert!(rejected.1["error"].as_str().unwrap().contains("T01"));
    let invalid = body(&planned, "finish_item", json!({"result":"缺证据"}));
    assert_eq!(
        f.request(Method::POST, ACTION, Some(&a), Some(invalid))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let invalid = body(
        &planned,
        "save_progress",
        json!({"result":"无效附件","next":"下载","files":["missing.csv"]}),
    );
    assert!(!f
        .request(Method::POST, ACTION, Some(&a), Some(invalid))
        .await
        .0
        .is_success());
    let stale = body(
        &planned,
        "finish_item",
        json!({"result":"结果","evidence":"验证"}),
    );
    f.ok(
        Method::POST,
        &format!(
            "/api/agent/works/update?workId={}",
            work["id"].as_str().unwrap()
        ),
        Some(&f.admin),
        Some(json!({"brief":"新要求"})),
    )
    .await;
    assert_eq!(
        f.request(Method::POST, ACTION, Some(&a), Some(stale))
            .await
            .0,
        StatusCode::CONFLICT
    );
    let fresh = f.agent_get(NEXT, &a).await;
    assert_eq!(fresh["brief"], "新要求");
    let handed = act(
        &f,
        &a,
        &fresh,
        "handoff",
        json!({"result":"已整理初稿","next":"按新要求复核"}),
    )
    .await;
    assert!(handed["relay"]["holder"].is_null());
    let ready = f.agent_get(NEXT, &b).await;
    assert_eq!(ready["current"]["result"], "已整理初稿");
    assert_eq!(ready["nextAction"]["body"]["action"], "take");
    let legacy = f
        .request(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(&b),
            Some(json!({"id":id,"action":"checkpoint","append":{}})),
        )
        .await;
    assert_eq!(legacy.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn explicit_collab_mode_and_next_keep_native_task_api() {
    let f = Fixture::new(&[]).await;
    let work = f.create_work("多角色", json!({"mode":"collab"})).await;
    let (dec, _) = f.join(&work, "decision", "指挥").await;
    let next = f.agent_get(NEXT, &dec).await;
    assert_eq!(next["mode"], "collab");
    assert_eq!(next["nextAction"]["path"], "/api/agent/tasks");
    assert_eq!(
        f.request(
            Method::POST,
            ACTION,
            Some(&dec),
            Some(json!({"action":"take"}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
}

async fn manage(f: &Fixture, work: &Value, action: &str, fill: Value) -> Value {
    let query = format!("?workId={}", work["id"].as_str().unwrap());
    let v = f.agent_get(&format!("{NEXT}{query}"), &f.admin).await;
    f.ok(
        Method::POST,
        &format!("{ACTION}{query}"),
        Some(&f.admin),
        Some(body(&v, action, fill)),
    )
    .await
}

#[tokio::test]
async fn authorized_dispatch_releases_after_step_and_binds_next_worker() {
    let f = Fixture::new(&[]).await;
    let (work, a, b) = setup(&f).await;
    let p = planned(&f, &a).await;
    let forged = json!({"action":"assign","version":p["version"],"requestId":"test-invalid","itemId":"T02","toSeat":"worker-2","instruction":"交给二号核对"});
    assert_eq!(
        f.request(Method::POST, ACTION, Some(&b), Some(forged))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    manage(&f, &work, "set_coordinator", json!({"toSeat":"worker-1"})).await;
    let p = f.agent_get(NEXT, &a).await;
    let assigned = act(
        &f,
        &a,
        &p,
        "assign",
        json!({"itemId":"T02","toSeat":"worker-2","instruction":"交给二号核对"}),
    )
    .await;
    let finished = act(
        &f,
        &a,
        &assigned,
        "finish_item",
        json!({"result":"首项整理","evidence":"两行"}),
    )
    .await;
    assert!(finished["relay"]["holder"].is_null());
    assert!(finished["nextAction"].is_null());
    let ready = f.agent_get(NEXT, &b).await;
    assert_eq!(ready["current"]["instruction"], "交给二号核对");
    let taken = act(&f, &b, &ready, "take", json!({"note":"已查阅上一步"})).await;
    assert_eq!(taken["current"]["id"], "T02");
    let legacy = f
        .request(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(&a),
            Some(json!({"id":work["longTaskId"],"action":"take"})),
        )
        .await;
    assert_eq!(legacy.0, StatusCode::CONFLICT);
    let result = act(
        &f,
        &b,
        &taken,
        "finish_item",
        json!({"result":"已核对","evidence":"两行一致"}),
    )
    .await;
    act(&f, &b, &result, "finish", json!({"report":"已完成"})).await;
    let re = manage(
        &f,
        &work,
        "reopen_item",
        json!({"itemId":"T01","reason":"增加了一行，重新验收"}),
    )
    .await;
    assert_eq!(re["current"]["id"], "T01");
    assert_eq!(re["checklist"]["items"][1]["status"], "done");
    assert_eq!(re["current"]["next"], "增加了一行，重新验收");
    assert!(re["report"].is_null());
}

#[tokio::test]
async fn work_files_are_bound_to_the_snapshot_and_revocation_releases_the_leg() {
    let f = Fixture::new(&[]).await;
    let (work, a, b) = setup(&f).await;
    let p = planned(&f, &a).await;
    let uploaded = f
        .client
        .put(format!("{}/api/agent/files?name=work.csv", f.base))
        .bearer_auth(&a)
        .body("a,b")
        .send()
        .await
        .unwrap();
    assert_eq!(uploaded.status(), StatusCode::CREATED);
    let saved = act(
        &f,
        &a,
        &p,
        "save_progress",
        json!({"result":"已整理工作副本","next":"核对","files":["work.csv"]}),
    )
    .await;
    assert_eq!(saved["current"]["files"][0]["name"], "work.csv");
    assert_eq!(
        saved["current"]["files"][0]["sha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    let member = f.agent_get("/api/agent/me", &a).await["identity"]["id"].clone();
    f.ok(
        Method::POST,
        &format!("/api/agent/revoke?workId={}", work["id"].as_str().unwrap()),
        Some(&f.admin),
        Some(json!({"memberId":member,"seatId":"worker-1"})),
    )
    .await;
    let next = f.agent_get(NEXT, &b).await;
    assert_eq!(next["nextAction"]["body"]["action"], "take");
    assert_eq!(
        next["files"][0]["sha256"],
        saved["current"]["files"][0]["sha256"]
    );
    let download = f
        .agent_get(next["files"][0]["path"].as_str().unwrap(), &b)
        .await;
    assert_eq!(download, "a,b");
    let after = act(&f, &b, &next, "take", json!({"note":"已下载首行"})).await;
    assert_eq!(after["current"]["result"], "已整理工作副本");
    assert_eq!(
        f.request(Method::GET, NEXT, Some(&a), None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

async fn put_csv(f: &Fixture, who: &str, name: &str, data: &'static str) -> (StatusCode, Value) {
    let resp = f
        .client
        .put(format!("{}/api/agent/files?name={name}", f.base))
        .bearer_auth(who)
        .header("content-type", "application/octet-stream")
        .body(data)
        .send()
        .await
        .unwrap();
    (resp.status(), resp.json().await.unwrap())
}

#[tokio::test]
async fn relay_file_retries_keep_one_copy_and_do_not_merge_versions_or_authors() {
    let f = Fixture::new(&[("WORK_FILE_MAX_COUNT", "4"), ("WORK_FILE_MAX_BYTES", "12")]).await;
    let (work, a, b) = setup(&f).await;
    let _ = planned(&f, &a).await;
    let (one, two) = tokio::join!(
        put_csv(&f, &a, "out.csv", "a,b"),
        put_csv(&f, &a, "out.csv", "a,b")
    );
    let (original, retry) = if one.0 == StatusCode::CREATED {
        (one, two)
    } else {
        (two, one)
    };
    assert_eq!(original.0, StatusCode::CREATED);
    assert_eq!(retry.0, StatusCode::OK);
    assert_eq!(retry.1["replayed"], true);
    assert_eq!(
        original.1["file"]["uploadedAt"],
        retry.1["file"]["uploadedAt"]
    );
    assert_eq!(retry.1["useInAction"]["files"], json!(["out.csv"]));
    let changed = put_csv(&f, &a, "out.csv", "a,c").await;
    assert_eq!(changed.1["file"]["name"], "out (2).csv");
    assert_eq!(
        put_csv(&f, &b, "out.csv", "a,c").await.1["file"]["name"],
        "out (3).csv"
    );
    let scoped = format!("out.csv&taskId={}", work["longTaskId"].as_str().unwrap());
    assert_eq!(
        put_csv(&f, &a, &scoped, "a,c").await.1["file"]["name"],
        "out (4).csv"
    );
    let again = put_csv(&f, &a, "out.csv", "a,c").await;
    assert_eq!(again.0, StatusCode::OK);
    assert_eq!(again.1["file"]["name"], "out (2).csv");
    assert!(!put_csv(&f, &a, "out.csv", "a,d").await.0.is_success());
    assert_eq!(
        f.agent_get(NEXT, &a).await["files"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[tokio::test]
async fn relay_file_evidence_links_an_exact_own_filename_without_overriding_explicit_files() {
    let f = Fixture::new(&[]).await;
    let (_, a, b) = setup(&f).await;
    let p = planned(&f, &a).await;
    let own = put_csv(&f, &a, "out.csv", "a,b").await.1;
    put_csv(&f, &b, "other.csv", "a,c").await;
    for evidence in ["other.csv", "查看 out.csv"] {
        let saved = act(
            &f,
            &a,
            &f.agent_get(NEXT, &a).await,
            "save_progress",
            json!({"result":"核对","next":"复核","evidence":evidence}),
        )
        .await;
        assert_eq!(saved["current"]["files"], json!([]));
    }
    assert_eq!(p["current"]["id"], "T01");
    let first = act(
        &f,
        &a,
        &f.agent_get(NEXT, &a).await,
        "finish_item",
        json!({"result":"两行","evidence":"out.csv","files":[]}),
    )
    .await;
    assert_eq!(first["checklist"]["items"][0]["files"], json!([]));
    let checked = act(
        &f,
        &a,
        &first,
        "finish_item",
        json!({"result":"已下载复核","evidence":"out.csv"}),
    )
    .await;
    let bound = &checked["checklist"]["items"][1]["files"][0];
    assert_eq!(bound["name"], "out.csv");
    assert_eq!(bound["sha256"], own["file"]["sha256"]);
}

#[tokio::test]
async fn directory_status_and_admin_exception_are_distinct_from_verified_completion() {
    let f = Fixture::new(&[]).await;
    let (work, a, _) = setup(&f).await;
    let p = planned(&f, &a).await;
    act(
        &f,
        &a,
        &p,
        "block",
        json!({"result":"缺表","next":"请补充源表"}),
    )
    .await;
    let list = f.agent_get("/api/agent/works", &f.admin).await;
    assert_eq!(list["works"][0]["relaySummary"]["status"], "blocked");
    assert_eq!(list["works"][0]["relaySummary"]["checklist"]["total"], 2);
    let url = format!(
        "/api/agent/tasks/control?workId={}",
        work["id"].as_str().unwrap()
    );
    let mut body = json!({"id":work["longTaskId"],"action":"complete"});
    assert_eq!(
        f.request(Method::POST, &url, Some(&f.admin), Some(body.clone()))
            .await
            .0,
        StatusCode::CONFLICT
    );
    body["note"] = json!("外部人工处理完毕");
    f.ok(Method::POST, &url, Some(&f.admin), Some(body)).await;
    let result = f.agent_get(NEXT, &a).await;
    assert!(result["report"]
        .as_str()
        .unwrap()
        .contains("外部人工处理完毕"));
    assert_eq!(result["checklist"]["completed"], 0);
    assert_eq!(result["checklist"]["manualClose"], true);
    let list = f.agent_get("/api/agent/works", &f.admin).await;
    assert_eq!(
        list["works"][0]["relaySummary"]["checklist"]["manualClose"],
        true
    );
    assert_eq!(result["nextAction"], Value::Null);
}

#[tokio::test]
async fn manual_force_rejects_a_stale_dialog_and_checks_same_seat_reentry() {
    let f = Fixture::new(&[]).await;
    let (work, a, b) = setup(&f).await;
    let p = planned(&f, &a).await;
    let url = format!(
        "/api/agent/tasks/relay?workId={}",
        work["id"].as_str().unwrap()
    );
    let change = |v: &Value, id: &str| json!({"id":work["longTaskId"],"action":"force","toSeat":id,"note":"确认已停止","version":v["version"]});
    let new = act(
        &f,
        &a,
        &p,
        "save_progress",
        json!({"result":"进行了新检查","next":"复核"}),
    )
    .await;
    assert_eq!(
        f.request(
            Method::POST,
            &url,
            Some(&f.admin),
            Some(change(&p, "worker-2"))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    f.ok(
        Method::POST,
        &url,
        Some(&f.admin),
        Some(change(&new, "worker-2")),
    )
    .await;
    let v = f.agent_get(NEXT, &b).await;
    assert_eq!(v["current"]["result"], "进行了新检查");
    f.ok(
        Method::POST,
        &url,
        Some(&f.admin),
        Some(change(&v, "worker-1")),
    )
    .await;
    let back = f.agent_get(NEXT, &a).await;
    assert_ne!(back["assignmentId"], new["assignmentId"]);
    let mut stale = body(
        &new,
        "save_progress",
        json!({"result":"来迟","next":"来迟"}),
    );
    stale["version"] = back["version"].clone();
    assert_eq!(
        f.request(Method::POST, ACTION, Some(&a), Some(stale))
            .await
            .0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn admin_plan_and_legacy_checkpoint_are_never_replaced() {
    let f = Fixture::new(&[]).await;
    let (work, a, _) = setup(&f).await;
    let p = manage(
        &f,
        &work,
        "create_plan",
        json!({"items":[{"title":"手工列项","acceptance":"已复核"}]}),
    )
    .await;
    assert_eq!(p["checklist"]["items"][0]["id"], "T01");
    let first = f.agent_get(NEXT, &a).await;
    let took = act(&f, &a, &first, "take", json!({})).await;
    assert_eq!(took["nextAction"]["body"]["action"], "save_progress");
    let other = f
        .create_work(
            "旧任务",
            json!({"mode":LONG,"workers":2,"reviewers":0,"sources":0}),
        )
        .await;
    let c = f.join(&other, "worker-1", "丙").await.0;
    let id = &other["longTaskId"];
    f.ok(
        Method::POST,
        "/api/agent/tasks/relay",
        Some(&c),
        Some(json!({"id":id,"action":"take"})),
    )
    .await;
    let checkpoint = json!({"id":id,"action":"checkpoint","append":{"text":"正做第二步","plan":[{"step":"整理","status":"done"},{"step":"核对","status":"doing"}],"next":"读 B2","verify":[{"cmd":"逐行检查","result":"pass"}]}});
    f.ok(
        Method::POST,
        "/api/agent/tasks/relay",
        Some(&c),
        Some(checkpoint.clone()),
    )
    .await;
    let next = f.agent_get(NEXT, &c).await;
    assert_eq!(next["checklist"]["imported"], true);
    assert_eq!(next["current"]["next"], "读 B2");
    assert_eq!(next["current"]["id"], "T02");
    assert_eq!(
        f.request(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(&c),
            Some(checkpoint)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn simple_guide_and_api_give_one_action_and_clarify_handback() {
    let f = Fixture::new(&[]).await;
    let guide = f.ok(Method::GET, "/agent/doc", None, None).await;
    let guide = guide.as_str().unwrap();
    for key in [
        "GET /api/agent/next",
        "POST /api/agent/action",
        "finish_item",
        "save_progress",
        "handoff",
        "assign",
        "requestId",
        "assignmentId",
        "/api/agent/invitations/preview",
        "/api/agent/claim",
        "/api/agent/files/download?name=",
    ] {
        assert!(guide.contains(key), "未记录 {key}");
    }
    let (work, a, b) = setup(&f).await;
    let p = planned(&f, &a).await;
    assert_eq!(p["relay"]["checkpointIntervalMin"], 10);
    assert!(p["instruction"].as_str().unwrap().contains("10"));
    assert!(p["relay"]["nextReportBy"].as_str().is_some());
    let guide = f.agent_get("/agent/doc", &a).await;
    assert!(guide.as_str().unwrap().contains("save_progress"));
    let parsed: Value = serde_json::from_str(
        guide
            .as_str()
            .unwrap()
            .split("```json\n")
            .nth(1)
            .expect("action template")
            .split("\n```")
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(parsed["body"]["action"], "save_progress");
    assert_eq!(parsed["body"]["version"], p["version"]);
    assert!(
        guide.as_str().unwrap().find("save_progress").unwrap()
            < guide.as_str().unwrap().find("## 任务清单").unwrap()
    );
    assert!(!guide.as_str().unwrap().contains("长任务直接"));
    let hand = act(
        &f,
        &a,
        &p,
        "handoff",
        json!({"result":"完成第一小段","next":"继续第二段"}),
    )
    .await;
    assert!(
        hand["nextAction"].is_null(),
        "交接成功后旧 AI 不应该被立即引导重新接手"
    );
    assert_eq!(
        f.agent_get(NEXT, &b).await["nextAction"]["body"]["action"],
        "take"
    );
    let wid = work["id"].as_str().unwrap();
    let id = &work["longTaskId"];
    let control = format!("/api/agent/tasks/control?workId={wid}");
    f.ok(
        Method::POST,
        &control,
        Some(&f.admin),
        Some(json!({"id":id,"action":"pause"})),
    )
    .await;
    let paused = f.agent_get(NEXT, &b).await;
    assert!(
        paused["nextAction"].is_null() && paused["alternatives"].as_array().unwrap().is_empty()
    );
    assert!(!f
        .agent_get("/agent/doc", &b)
        .await
        .as_str()
        .unwrap()
        .contains("POST /api/agent/action"));
    f.ok(
        Method::POST,
        &control,
        Some(&f.admin),
        Some(json!({"id":id,"action":"resume"})),
    )
    .await;
    f.ok(
        Method::POST,
        &format!("/api/agent/works/update?workId={wid}"),
        Some(&f.admin),
        Some(json!({"archived":true})),
    )
    .await;
    let archived = f.agent_get(NEXT, &b).await;
    assert!(
        archived["nextAction"].is_null() && archived["alternatives"].as_array().unwrap().is_empty()
    );
}

#[tokio::test]
async fn competing_actions_retries_and_reopened_steps_are_safe() {
    let f = Fixture::new(&[]).await;
    let (work, a, b) = setup(&f).await;
    let ta = body(&f.agent_get(NEXT, &a).await, "take", json!({}));
    let tb = body(&f.agent_get(NEXT, &b).await, "take", json!({}));
    let (res_a, res_b) = tokio::join!(
        f.request(Method::POST, ACTION, Some(&a), Some(ta.clone())),
        f.request(Method::POST, ACTION, Some(&b), Some(tb.clone()))
    );
    assert_eq!(
        usize::from(res_a.0.is_success()) + usize::from(res_b.0.is_success()),
        1
    );
    let (worker, request) = if res_a.0.is_success() {
        (&a, ta)
    } else {
        (&b, tb)
    };
    let took = f
        .ok(Method::POST, ACTION, Some(worker), Some(request))
        .await;
    assert_eq!(took["replayed"], true);
    assert_eq!(took["relay"]["leg"], 1);
    let mut p=act(&f,worker,&took,"create_plan",json!({"items":[{"title":"步骤 1","acceptance":"通过 1"},{"title":"步骤 2","acceptance":"通过 2"}]})).await;
    p = act(
        &f,
        worker,
        &p,
        "finish_item",
        json!({"result":"完成第一步","evidence":"第一步已验证"}),
    )
    .await;
    let err = body(
        &p,
        "save_progress",
        json!({"itemId":"T01","result":"试图覆盖","next":"无"}),
    );
    assert_eq!(
        f.request(Method::POST, ACTION, Some(worker), Some(err))
            .await
            .0,
        StatusCode::CONFLICT
    );
    let p = act(
        &f,
        worker,
        &p,
        "finish_item",
        json!({"result":"完成第二步","evidence":"第二步已验证"}),
    )
    .await;
    let deliver = body(&p, "finish", json!({"report":"完整交付"}));
    let result = f
        .ok(Method::POST, ACTION, Some(worker), Some(deliver.clone()))
        .await;
    assert_eq!(result["status"], "done");
    let again = f
        .ok(Method::POST, ACTION, Some(worker), Some(deliver))
        .await;
    assert_eq!(again["replayed"], true);
    let returned = manage(
        &f,
        &work,
        "reopen_item",
        json!({"itemId":"T01","reason":"补做一项验证"}),
    )
    .await;
    assert_eq!(returned["report"], Value::Null);
    assert_ne!(returned["lastProgress"]["text"], "完整交付");
}

#[tokio::test]
async fn admin_and_ai_receive_consistent_file_and_requirement_changes() {
    let f = Fixture::new(&[]).await;
    let (work, a, b) = setup(&f).await;
    let q = format!("?workId={}", work["id"].as_str().unwrap());
    let p = planned(&f, &a).await;
    let u = f
        .client
        .put(format!("{}/api/agent/files{q}&name=test.csv", f.base))
        .bearer_auth(&f.admin)
        .body("a,b")
        .send()
        .await
        .unwrap();
    assert!(u.status().is_success());
    let saved = act(
        &f,
        &a,
        &p,
        "save_progress",
        json!({"result":"分析完毕","next":"核实","files":["test.csv"]}),
    )
    .await;
    let detail = f
        .agent_get(
            &format!(
                "/api/agent/tasks{q}&id={}",
                work["longTaskId"].as_str().unwrap()
            ),
            &f.admin,
        )
        .await;
    assert_eq!(detail["task"]["files"][0]["name"], "test.csv");
    assert_eq!(detail["task"]["checklist"]["version"], saved["version"]);
    let response = f
        .request(
            Method::POST,
            "/api/agent/works/update",
            Some(&b),
            Some(json!({"brief":"改掉当前任务"})),
        )
        .await;
    assert_eq!(response.0, StatusCode::FORBIDDEN);
    f.ok(
        Method::DELETE,
        &format!("/api/agent/files{q}&name=test.csv"),
        Some(&f.admin),
        None,
    )
    .await;
    let after = f.agent_get(NEXT, &b).await;
    assert_eq!(after["missingFiles"][0]["name"], "test.csv");
    let stuck = act(
        &f,
        &a,
        &saved,
        "block",
        json!({"result":"附件被撤销","next":"请补回原文件"}),
    )
    .await;
    assert_eq!(stuck["current"]["status"], "blocked");
}

#[tokio::test]
async fn a_handoff_without_a_plan_keeps_the_planners_note_and_receipt() {
    let f = Fixture::new(&[]).await;
    let (_, a, b) = setup(&f).await;
    let first = f.agent_get(NEXT, &a).await;
    let took = act(&f, &a, &first, "take", json!({})).await;
    let hand = act(
        &f,
        &a,
        &took,
        "handoff",
        json!({"note":"已经比对基础资料，第二份须补全"}),
    )
    .await;
    assert!(hand["nextAction"].is_null());
    let waiting = f.agent_get(NEXT, &b).await;
    assert!(waiting["lastHandoff"]["text"]
        .as_str()
        .unwrap_or("")
        .contains("第二份须补全"));
    let doc = f.agent_get("/agent/doc", &b).await;
    assert!(doc.as_str().unwrap().contains("第二份须补全"));
    let next = act(
        &f,
        &b,
        &waiting,
        "take",
        json!({"note":"检查到第二份缺少末行"}),
    )
    .await;
    assert_eq!(next["nextAction"]["body"]["action"], "create_plan");
}

#[tokio::test]
async fn a_directed_item_can_be_reassigned_while_the_target_is_away() {
    let f = Fixture::new(&[]).await;
    let (work, a, b) = setup(&f).await;
    let plan=manage(&f,&work,"create_plan",json!({"items":[{"title":"清点","acceptance":"数量无误"},{"title":"录入","acceptance":"每项一条"}]})).await;
    assert_eq!(plan["checklist"]["completed"], 0);
    let v = manage(
        &f,
        &work,
        "assign",
        json!({"itemId":"T01","toSeat":"worker-1","instruction":"先清点"}),
    )
    .await;
    assert_eq!(v["checklist"]["assignedSeat"], "worker-1");
    assert_eq!(v["relay"]["nextSeat"], "worker-1");
    assert!(f.agent_get(NEXT, &b).await["nextAction"].is_null());
    let old = f.agent_get(NEXT, &a).await;
    manage(
        &f,
        &work,
        "assign",
        json!({"itemId":"T01","toSeat":"worker-2","instruction":"改由二号清点"}),
    )
    .await;
    assert_eq!(
        f.request(
            Method::POST,
            ACTION,
            Some(&a),
            Some(body(&old, "take", json!({})))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let ready = f.agent_get(NEXT, &b).await;
    assert_eq!(ready["relay"]["nextSeat"], "worker-2");
    let actual = act(&f, &b, &ready, "take", json!({})).await;
    assert_eq!(actual["current"]["instruction"], "改由二号清点");
    assert_eq!(actual["relay"]["holder"], "worker-2");
    assert!(actual["relay"]["nextSeat"].is_null());
}

#[tokio::test]
async fn a_new_execution_cannot_inject_a_precompleted_legacy_plan() {
    let f = Fixture::new(&[]).await;
    let (work, a, _) = setup(&f).await;
    let initial = f.agent_get(NEXT, &a).await;
    let p = act(&f, &a, &initial, "take", json!({})).await;
    let legacy = json!({"id":work["longTaskId"],"action":"checkpoint","append":{"text":"跳过清单","plan":[{"step":"整理","status":"done"}],"next":"结束","verify":[{"cmd":"检查","result":"pass"}]}});
    let response = f
        .request(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(&a),
            Some(legacy),
        )
        .await;
    assert_eq!(response.0, StatusCode::CONFLICT);
    let fresh = f.agent_get(NEXT, &a).await;
    assert_eq!(p["version"], fresh["version"]);
    assert_eq!(fresh["nextAction"]["body"]["action"], "create_plan");
}

#[tokio::test]
async fn claim_and_identity_point_to_next_and_a_free_task_has_no_execution_owner() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "接入",
            json!({"mode":LONG,"workers":2,"reviewers":0,"sources":0}),
        )
        .await;
    let (token, claim) = f.join(&work, "worker-2", "乙").await;
    assert_eq!(claim["next"], NEXT);
    assert_eq!(f.agent_get("/api/agent/me", &token).await["next"], NEXT);
    let detail = format!(
        "/api/agent/tasks?id={}",
        work["longTaskId"].as_str().unwrap()
    );
    assert!(f.agent_get(&detail, &token).await["task"]["owner"].is_null());
    let v = planned(&f, &token).await;
    assert_eq!(
        f.agent_get(&detail, &token).await["task"]["owner"],
        "worker-2"
    );
    act(
        &f,
        &token,
        &v,
        "handoff",
        json!({"result":"整理完成一半","next":"读下一行"}),
    )
    .await;
    assert!(f.agent_get(&detail, &token).await["task"]["owner"].is_null());
}

#[tokio::test]
async fn revoking_a_member_prevents_a_pending_upload_from_publishing() {
    let f = Fixture::new(&[]).await;
    let (work, a, b) = setup(&f).await;
    let member = f.agent_get("/api/agent/me", &a).await["identity"]["id"].clone();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<&'static str, std::io::Error>>(2);
    let upload = f
        .client
        .put(format!("{}/api/agent/files?name=incomplete.csv", f.base))
        .bearer_auth(&a)
        .body(reqwest::Body::wrap_stream(
            tokio_stream::wrappers::ReceiverStream::new(rx),
        ));
    let sending = tokio::spawn(upload.send());
    tx.send(Ok("first ")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while std::fs::read_dir(f.dir.join("data/tmp"))
            .unwrap()
            .next()
            .is_none()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("upload has started");
    f.ok(
        Method::POST,
        &format!("/api/agent/revoke?workId={}", work["id"].as_str().unwrap()),
        Some(&f.admin),
        Some(json!({"memberId":member,"seatId":"worker-1"})),
    )
    .await;
    tx.send(Ok("last")).await.unwrap();
    drop(tx);
    assert_eq!(
        sending.await.unwrap().unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(f.agent_get(NEXT, &b).await["files"], json!([]));
    assert!(std::fs::read_dir(f.dir.join("data/tmp"))
        .unwrap()
        .next()
        .is_none());
}

#[tokio::test]
async fn the_window_is_a_save_reminder_not_an_automatic_transfer() {
    use sqlx::Connection;
    let f = Fixture::new(&[]).await;
    let (_, a, b) = setup(&f).await;
    let original = planned(&f, &a).await;
    let mut db = sqlx::SqliteConnection::connect(&format!(
        "sqlite://{}",
        f.dir.join("data/state.db").display()
    ))
    .await
    .unwrap();
    let now = chrono::Utc::now();
    let start = (now - chrono::Duration::minutes(290)).to_rfc3339();
    let last = (now - chrono::Duration::minutes(11)).to_rfc3339();
    sqlx::query("UPDATE relay_legs SET started_at=? WHERE ended_at IS NULL")
        .bind(&start)
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("UPDATE task_relay SET leg_started_at=?,last_checkpoint_at=?")
        .bind(start)
        .bind(&last)
        .execute(&mut db)
        .await
        .unwrap();
    f.agent_get("/api/agent/heartbeat", &a).await;
    let view = f.agent_get(NEXT, &a).await;
    assert_eq!(view["relay"]["lastCheckpointAt"], last);
    assert_eq!(view["relay"]["checkpointDue"], true);
    assert_eq!(view["relay"]["windowEndingSoon"], true);
    assert!(view["instruction"]
        .as_str()
        .unwrap()
        .contains("预计可用时长"));
    assert!(view["instruction"].as_str().unwrap().contains("handoff"));
    assert_eq!(view["assignmentId"], original["assignmentId"]);
    assert!(f.agent_get(NEXT, &b).await["nextAction"].is_null());
    let ready = act(
        &f,
        &a,
        &view,
        "handoff",
        json!({"result":"已检查第一行","next":"从第二行开始"}),
    )
    .await;
    assert_eq!(ready["relay"]["windowEndingSoon"], false);
    assert_eq!(
        f.agent_get(NEXT, &b).await["nextAction"]["body"]["action"],
        "take"
    );
}

#[tokio::test]
async fn changing_the_future_plan_keeps_item_ids_and_does_not_restart_current_work() {
    let f = Fixture::new(&[]).await;
    let (work, a, _) = setup(&f).await;
    let p = planned(&f, &a).await;
    let saved = act(
        &f,
        &a,
        &p,
        "save_progress",
        json!({"result":"读到第二行","next":"继续整理"}),
    )
    .await;
    manage(
        &f,
        &work,
        "add_item",
        json!({"title":"对账","acceptance":"账目相等","reason":"补充验证"}),
    )
    .await;
    manage(
        &f,
        &work,
        "edit_item",
        json!({"itemId":"T02","title":"交付核对表","acceptance":"可下载","reason":"明确交付"}),
    )
    .await;
    let moved = manage(
        &f,
        &work,
        "move_item",
        json!({"itemId":"T03","beforeId":"T02","reason":"先对账再交付"}),
    )
    .await;
    assert_eq!(moved["current"], saved["current"]);
    assert_eq!(moved["checklist"]["items"][2]["id"], "T02");
    assert_eq!(moved["checklist"]["items"][2]["acceptance"], "可下载");
    let v = f.agent_get(NEXT, &a).await;
    let result = act(
        &f,
        &a,
        &v,
        "finish_item",
        json!({"result":"整理好","evidence":"共有两行"}),
    )
    .await;
    assert_eq!(result["current"]["id"], "T03");
    assert_eq!(result["assignmentId"], saved["assignmentId"]);
}

#[tokio::test]
async fn examples_in_the_public_guide_are_valid_fills_for_live_templates() {
    let f = Fixture::new(&[]).await;
    let (_, a, _) = setup(&f).await;
    let doc = f.ok(Method::GET, "/agent/doc", None, None).await;
    let examples: Vec<Value> = doc
        .as_str()
        .unwrap()
        .split("### 填写示例")
        .nth(1)
        .unwrap()
        .split("### 保存频率")
        .next()
        .unwrap()
        .split("```json\n")
        .skip(1)
        .map(|b| serde_json::from_str(b.split("\n```").next().unwrap()).unwrap())
        .collect();
    assert_eq!(examples.len(), 3);
    let first = f.agent_get(NEXT, &a).await;
    let took = act(&f, &a, &first, "take", json!({})).await;
    let mut current = act(&f, &a, &took, "create_plan", examples[0].clone()).await;
    for (action, example) in ["save_progress", "finish_item"]
        .into_iter()
        .zip(examples.into_iter().skip(1))
    {
        for name in example["files"].as_array().unwrap() {
            let uploaded = f
                .client
                .put(format!("{}/api/agent/files", f.base))
                .query(&[("name", name.as_str().unwrap())])
                .bearer_auth(&a)
                .body("a,b")
                .send()
                .await
                .unwrap();
            assert_eq!(uploaded.status(), StatusCode::CREATED);
        }
        current = act(&f, &a, &current, action, example).await;
    }
    assert_eq!(current["current"]["id"], "T02");
    assert_eq!(current["checklist"]["completed"], 1);
    assert!(current["missingFiles"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn terminal_legacy_guide_cannot_direct_a_new_agent_to_resume() {
    use sqlx::Connection;
    let f = Fixture::new(&[]).await;
    let (w, a, _) = setup(&f).await;
    let id = &w["longTaskId"];
    let legacy = "/api/agent/tasks/relay";
    f.ok(
        Method::POST,
        legacy,
        Some(&a),
        Some(json!({"id":id,"action":"take"})),
    )
    .await;
    let checkpoint = json!({"id":id,"action":"checkpoint","append":{"text":"旧记录","plan":[{"step":"准备","status":"done"},{"step":"复查","status":"doing"}],"next":"从头执行","verify":[{"cmd":"检查","result":"pass"}]}});
    f.ok(Method::POST, legacy, Some(&a), Some(checkpoint)).await;
    // Model the pre-upgrade database, in which a report closed the task directly.
    let mut db = sqlx::SqliteConnection::connect(&format!(
        "sqlite://{}",
        f.dir.join("data/state.db").display()
    ))
    .await
    .unwrap();
    sqlx::query("UPDATE tasks SET status='done'")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("UPDATE relay_legs SET ended_at=started_at")
        .execute(&mut db)
        .await
        .unwrap();
    let v = f.agent_get(NEXT, &a).await;
    assert_eq!(v["checklist"]["historical"], true);
    assert!(v["nextAction"].is_null());
    assert!(v["current"].is_null());
    let doc = f.agent_get("/agent/doc", &a).await;
    let doc = doc.as_str().unwrap();
    assert!(doc.contains("原计划快照"));
    assert!(!doc.contains("从头执行"));
    assert!(!doc.contains("[进行中]"));
    assert!(!doc.contains("[待办]"));
    assert!(!doc.contains("POST /api/agent/action"));
}

#[tokio::test]
async fn a_first_planner_gets_whole_job_guidance_and_a_reusable_upload_recipe() {
    let f = Fixture::new(&[]).await;
    let (_, a, _) = setup(&f).await;
    let took = act(&f, &a, &f.agent_get(NEXT, &a).await, "take", json!({})).await;
    for key in ["整个任务", "下一位", "验收", "立即执行"] {
        assert!(
            took["instruction"].as_str().unwrap().contains(key),
            "missing {key}"
        );
    }
    let sample = &took["nextAction"]["example"]["items"];
    assert!(sample.as_array().unwrap().len() >= 2);
    assert!(sample[1]["acceptance"]
        .as_str()
        .is_some_and(|text| !text.is_empty()));
    let steps = act(
        &f,
        &a,
        &took,
        "create_plan",
        json!({"items":[{"title":"核对原表并交付","acceptance":"可下载"}]}),
    )
    .await;
    assert!(steps["instruction"].as_str().unwrap().contains("开始执行"));
    let instructions = steps["instruction"].as_str().unwrap();
    for term in ["先用 save_progress 报开工", "result", "next", "成功后"] {
        assert!(instructions.contains(term), "missing {term}");
    }
    let ack = act(
        &f,
        &a,
        &steps,
        "save_progress",
        json!({"result":"取得原表，尚未处理","next":"核对第一行"}),
    )
    .await;
    assert!(!ack["instruction"].as_str().unwrap().contains("报开工"));
    for doc in [
        f.agent_get("/agent/doc", &a).await,
        f.ok(Method::GET, "/agent/doc", None, None).await,
    ] {
        let text = doc.as_str().unwrap();
        for phrase in [
            "PUT /api/agent/files?name=",
            "application/octet-stream",
            "file.name",
            "finish_item_and_handoff",
        ] {
            assert!(text.contains(phrase), "missing {phrase}");
        }
    }
    assert_eq!(steps["upload"]["method"], "PUT");
    assert_eq!(steps["upload"]["contentType"], "application/octet-stream");
    let path = steps["upload"]["path"]
        .as_str()
        .unwrap()
        .replace("{name}", "a%23b.csv");
    let resp = f
        .client
        .put(format!("{}{}", f.base, path))
        .bearer_auth(&a)
        .header(
            "Content-Type",
            steps["upload"]["contentType"].as_str().unwrap(),
        )
        .body("a,b")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let uploaded: Value = resp.json().await.unwrap();
    assert_eq!(uploaded["file"]["name"], "a#b.csv");
    assert_eq!(uploaded["useInAction"]["files"], json!(["a#b.csv"]));
    let after = act(
        &f,
        &a,
        &ack,
        "finish_item",
        json!({"result":"已上传","evidence":"可下载","files":uploaded["useInAction"]["files"]}),
    )
    .await;
    assert_eq!(
        after["checklist"]["items"][0]["files"][0]["sha256"],
        uploaded["file"]["sha256"]
    );
    assert!(after["instruction"].as_str().unwrap().contains("最新要求"));
}

#[tokio::test]
async fn wrong_upload_format_says_exactly_how_to_recover_and_stores_nothing() {
    let f = Fixture::new(&[]).await;
    let (_, a, _) = setup(&f).await;
    for (method, code) in [
        (Method::POST, StatusCode::METHOD_NOT_ALLOWED),
        (Method::PUT, StatusCode::UNSUPPORTED_MEDIA_TYPE),
    ] {
        let res = f
            .client
            .request(method, format!("{}/api/agent/files?name=bad.csv", f.base))
            .bearer_auth(&a)
            .header("Content-Type", "multipart/form-data; boundary=ABC")
            .body("file")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), code);
        let json: Value = res.json().await.unwrap();
        let hint = json["error"].as_str().unwrap();
        assert!(
            hint.contains("PUT /api/agent/files?name=")
                && hint.contains("application/octet-stream")
        );
    }
    assert_eq!(f.agent_get(NEXT, &a).await["files"], json!([]));
}

#[tokio::test]
async fn finishing_and_handing_off_does_not_falsely_start_the_next_item() {
    let f = Fixture::new(&[]).await;
    let (_, a, b) = setup(&f).await;
    let p = planned(&f, &a).await;
    let op = "finish_item_and_handoff";
    assert!(p["alternatives"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["body"]["action"] == op));
    let invalid = body(&p, op, json!({"result":"完成首项","next":"先查 B2"}));
    assert_eq!(
        f.request(Method::POST, ACTION, Some(&a), Some(invalid))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(f.agent_get(NEXT, &a).await["version"], p["version"]);
    let submission = body(
        &p,
        op,
        json!({"result":"完成首项","evidence":"两行齐全","next":"先查 B2"}),
    );
    let v = f
        .ok(Method::POST, ACTION, Some(&a), Some(submission.clone()))
        .await;
    assert_eq!(v["checklist"]["completed"], 1);
    assert_eq!(v["current"]["id"], "T02");
    assert_eq!(v["current"]["status"], "todo");
    assert_eq!(v["current"]["result"], "");
    assert!(v["relay"]["holder"].is_null() && v["nextAction"].is_null());
    assert_eq!(v["checklist"]["items"][0]["evidence"], "两行齐全");
    let n = f.agent_get(NEXT, &b).await;
    assert_eq!(n["nextAction"]["body"]["action"], "take");
    assert!(n["lastHandoff"]["text"]
        .as_str()
        .unwrap()
        .contains("先查 B2"));
    let take = act(&f, &b, &n, "take", json!({"note":"已核查首项"})).await;
    assert_eq!(take["current"]["id"], "T02");
    assert!(take["instruction"].as_str().unwrap().contains("交接"));
    let again = f.ok(Method::POST, ACTION, Some(&a), Some(submission)).await;
    assert_eq!(again["replayed"], true);
    assert_eq!(again["relay"]["holder"], "worker-2");
    let finished = act(
        &f,
        &b,
        &take,
        op,
        json!({"result":"核对完成","evidence":"两行无差异","next":"请复核后报告"}),
    )
    .await;
    assert!(finished["relay"]["holder"].is_null() && finished["nextAction"].is_null());
    let ready = f.agent_get(NEXT, &a).await;
    let taken = act(&f, &a, &ready, "take", json!({"note":"已复核交付"})).await;
    assert_eq!(taken["nextAction"]["body"]["action"], "finish");
}

#[tokio::test]
async fn ordinary_item_completion_makes_the_remaining_execution_right_explicit() {
    let f = Fixture::new(&[]).await;
    let (_, a, b) = setup(&f).await;
    let p = planned(&f, &a).await;
    let v = act(
        &f,
        &a,
        &p,
        "finish_item",
        json!({"result":"已整理","evidence":"两行齐全"}),
    )
    .await;
    assert_eq!(v["relay"]["holder"], "worker-1");
    assert!(v["instruction"].as_str().unwrap().contains("仍持有执行权"));
    assert!(f.agent_get(NEXT, &b).await["nextAction"].is_null());
}

#[tokio::test]
async fn an_online_previous_member_does_not_mean_that_the_next_worker_should_wait() {
    let f = Fixture::new(&[]).await;
    let (_, a, b) = setup(&f).await;
    let p = planned(&f, &a).await;
    act(
        &f,
        &a,
        &p,
        "handoff",
        json!({"result":"整理了第一行","next":"继续查 B2"}),
    )
    .await;
    f.agent_get("/api/agent/heartbeat", &a).await;
    let view = f.agent_get(NEXT, &b).await;
    assert_eq!(view["nextAction"]["body"]["action"], "take");
    assert_eq!(view["relay"]["canTake"], true);
    for key in ["现在可以接手", "在线", "立即提交", "take"] {
        assert!(
            view["instruction"].as_str().unwrap().contains(key),
            "missing {key}"
        );
    }
}

#[tokio::test]
async fn a_misplaced_completion_is_explained_and_finish_requires_a_server_receipt() {
    let f = Fixture::new(&[]).await;
    let (_, a, _) = setup(&f).await;
    let p = planned(&f, &a).await;
    let wrong = body(
        &p,
        "save_progress",
        json!({"result":"整理完毕","evidence":"两行已逐行检查"}),
    );
    let res = f.request(Method::POST, ACTION, Some(&a), Some(wrong)).await;
    assert_eq!(res.0, StatusCode::BAD_REQUEST);
    let hint = res.1["error"].as_str().unwrap();
    assert!(hint.contains("finish_item") && hint.contains("next"));
    let v = act(
        &f,
        &a,
        &p,
        "finish_item",
        json!({"result":"整理完毕","evidence":"两行已检查"}),
    )
    .await;
    let last = act(
        &f,
        &a,
        &v,
        "finish_item",
        json!({"result":"核对完毕","evidence":"两行相同"}),
    )
    .await;
    assert_eq!(last["status"], "in_progress");
    assert_eq!(last["report"], Value::Null);
    for key in ["尚未交付", "finish", "status", "done", "report"] {
        assert!(
            last["instruction"].as_str().unwrap().contains(key),
            "missing {key}"
        );
    }
    let confirmed = act(
        &f,
        &a,
        &last,
        "finish",
        json!({"report":"两行核对后均一致"}),
    )
    .await;
    assert_eq!(confirmed["status"], "done");
    assert_eq!(confirmed["report"], "两行核对后均一致");
    assert_eq!(f.agent_get(NEXT, &a).await["report"], confirmed["report"]);
}

async fn request_join_and_start(f: &Fixture, work: &Value, seat: &str) -> Value {
    let invite = f.invite(work["id"].as_str().unwrap(), seat).await;
    f.ok(
        Method::POST,
        "/api/agent/claim",
        None,
        Some(json!({"invite":invite,"seatId":seat,"name":format!("成员{seat}"),"start":true})),
    )
    .await
}

#[tokio::test]
async fn start_during_claim_is_opt_in_serialized_and_never_steals_a_leg() {
    let f = Fixture::new(&[]).await;
    let w = f
        .create_work(
            "同时接入",
            json!({"mode":LONG,"workers":3,"reviewers":0,"sources":0}),
        )
        .await;
    let (one, two) = tokio::join!(
        request_join_and_start(&f, &w, "worker-1"),
        request_join_and_start(&f, &w, "worker-2")
    );
    let (winner, observer) = if one["started"] == true {
        (one, two)
    } else {
        (two, one)
    };
    assert_eq!(winner["started"], true);
    assert_eq!(observer["started"], false);
    let a = winner["token"].as_str().unwrap();
    let p = f.agent_get(NEXT, a).await;
    assert_eq!(p["nextAction"]["body"]["action"], "create_plan");
    assert_eq!(p["relay"]["leg"], 1);
    assert_eq!(p["assignmentId"], winner["assignmentId"]);
    assert_eq!(p["relay"]["holder"], winner["identity"]["seatId"]);
    let observers = f.agent_get(NEXT, observer["token"].as_str().unwrap()).await;
    assert!(observers["nextAction"].is_null());
    let bad = f
        .request(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(a),
            Some(json!({"id":w["longTaskId"],"action":"drop"})),
        )
        .await;
    assert_eq!(bad.0, StatusCode::CONFLICT);
    act(&f, a, &p, "handoff", json!({"note":"待核对原始资料"})).await;
    let later = request_join_and_start(&f, &w, "worker-3").await;
    assert_eq!(later["started"], false);
    let recovery = f.agent_get(NEXT, later["token"].as_str().unwrap()).await;
    assert_eq!(recovery["nextAction"]["body"]["action"], "take");
    assert!(recovery["nextAction"]["body"]["note"].is_string());
    assert!(recovery["relay"]["holder"].is_null());
}

#[tokio::test]
async fn invalid_start_does_not_consume_the_code_and_plain_claim_stays_read_only() {
    let f = Fixture::new(&[]).await;
    let w = f
        .create_work(
            "接入检查",
            json!({"mode":LONG,"workers":2,"reviewers":0,"sources":0}),
        )
        .await;
    let invite = f.invite(w["id"].as_str().unwrap(), "worker-1").await;
    let preview = f
        .ok(
            Method::POST,
            "/api/agent/invitations/preview",
            None,
            Some(json!({"invite":invite})),
        )
        .await;
    assert_eq!(preview["work"]["mode"], "long_task");
    assert_eq!(preview["work"]["id"], w["id"]);
    assert_eq!(preview["taskId"], w["longTaskId"]);
    assert!(preview.get("token").is_none() && preview.get("brief").is_none());
    let mut body = json!({"invite":invite,"name":"执行","seatId":"worker-1","start":"yes"});
    assert_eq!(
        f.request(Method::POST, "/api/agent/claim", None, Some(body.clone()))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    body.as_object_mut().unwrap().remove("start");
    let claim = f
        .ok(Method::POST, "/api/agent/claim", None, Some(body))
        .await;
    assert_eq!(claim["started"], false);
    let v = f.agent_get(NEXT, claim["token"].as_str().unwrap()).await;
    assert_eq!(v["nextAction"]["body"]["action"], "take");
    assert!(v["instruction"].as_str().unwrap().contains("空清单"));
    let q = format!(
        "/api/agent/tasks/control?workId={}",
        w["id"].as_str().unwrap()
    );
    f.ok(
        Method::POST,
        &q,
        Some(&f.admin),
        Some(json!({"id":w["longTaskId"],"action":"pause"})),
    )
    .await;
    let second = request_join_and_start(&f, &w, "worker-2").await;
    assert_eq!(second["started"], false);
    let paused = f.agent_get(NEXT, second["token"].as_str().unwrap()).await;
    assert_eq!(paused["status"], "paused");
    assert!(paused["nextAction"].is_null());
    assert!(paused["relay"]["holder"].is_null());
    let collab = f.create_work("原流程", json!({"mode":"collab"})).await;
    let plain = request_join_and_start(&f, &collab, "worker-1").await;
    assert_eq!(plain["started"], false);
}

#[tokio::test]
async fn failed_first_execution_rolls_back_the_identity_and_invitation_together() {
    use sqlx::Connection;
    let f = Fixture::new(&[]).await;
    let w = f
        .create_work(
            "认领事务",
            json!({"mode":LONG,"workers":2,"reviewers":0,"sources":0}),
        )
        .await;
    let invite = f.invite(w["id"].as_str().unwrap(), "worker-1").await;
    let body = json!({"invite":invite,"name":"小组","seatId":"worker-1","start":true});
    let mut db = sqlx::SqliteConnection::connect(&format!(
        "sqlite://{}",
        f.dir.join("data/state.db").display()
    ))
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER reject_leg BEFORE INSERT ON relay_legs BEGIN SELECT RAISE(ABORT, 'test-only'); END").execute(&mut db).await.unwrap();
    let res = f
        .request(Method::POST, "/api/agent/claim", None, Some(body.clone()))
        .await;
    assert_eq!(res.0, StatusCode::INTERNAL_SERVER_ERROR);
    sqlx::query("DROP TRIGGER reject_leg")
        .execute(&mut db)
        .await
        .unwrap();
    let ready = f
        .ok(Method::POST, "/api/agent/claim", None, Some(body))
        .await;
    assert_eq!(ready["started"], true);
    assert_eq!(
        f.agent_get(NEXT, ready["token"].as_str().unwrap()).await["relay"]["leg"],
        1
    );
}

#[tokio::test]
async fn cli_join_start_can_go_straight_to_planning() {
    let f = Fixture::new(&[]).await;
    let w = f
        .create_work(
            "命令行接入",
            json!({"mode":LONG,"workers":2,"reviewers":0,"sources":0}),
        )
        .await;
    let invite = f.invite(w["id"].as_str().unwrap(), "worker-1").await;
    let p = f.dir.join("cli-start.json");
    let out = Command::new(BIN)
        .args(["agent", "--profile"])
        .arg(&p)
        .args(["join", &f.base, "--start"])
        .env("AGENT_NAME", "接力助手")
        .env("AGENT_SEAT", "worker-1")
        .env("AGENT_INVITE", &invite)
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let profile: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    let key = profile["token"].as_str().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains(key));
    assert_eq!(
        f.agent_get(NEXT, key).await["nextAction"]["body"]["action"],
        "create_plan"
    );
}
