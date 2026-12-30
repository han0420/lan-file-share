use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Value};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;
use tokio::process::{Child, Command};

const ADMIN_KEY: &str = "admin-fixture-key-0123456789abcdef";
const BIN: &str = env!("CARGO_BIN_EXE_lan-file-share");
// The OS temporarily releases a chosen port between free_port() and the child's bind.
// Serialize only startup. Requests, including the concurrency tests, still run in parallel.
static SERVER_START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    child: Child,
    base: String,
    dir: PathBuf,
    _temp: TempDir,
    client: Client,
    admin: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.local_addr().unwrap().port()
}

async fn wait_for_server(client: &Client, base: &str, child: &mut Child) {
    for _ in 0..320 {
        if let Some(status) = child.try_wait().expect("check test server") {
            panic!("test server {base} exited during startup: {status}");
        }
        if client
            .get(format!("{base}/agent"))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("test server {base} did not become ready");
}

impl Fixture {
    async fn new(envs: &[(&str, &str)]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let _start = SERVER_START.lock().await;
        let port = free_port();
        let base = format!("http://127.0.0.1:{port}");
        let admin = envs
            .iter()
            .find(|(k, _)| *k == "AGENT_ADMIN_KEY")
            .map(|(_, v)| v.to_string())
            .unwrap_or_else(|| ADMIN_KEY.to_string());
        let mut command = Command::new(BIN);
        command
            .arg("serve")
            .current_dir(&dir)
            .env("LAN_FILE_SHARE_HOME", &dir)
            .env("PORT", port.to_string())
            .env("HOST", "127.0.0.1")
            .env("AGENT_ADMIN_KEY", &admin)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (key, value) in envs {
            command.env(key, value);
        }
        let mut child = command.kill_on_drop(true).spawn().expect("spawn server");
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        wait_for_server(&client, &base, &mut child).await;
        Self {
            child,
            base,
            dir,
            _temp: temp,
            client,
            admin,
        }
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = self
            .client
            .request(method, format!("{}{}", self.base, path));
        if let Some(token) = token {
            builder = builder.header("Authorization", format!("Bearer {token}"));
        }
        if let Some(body) = body {
            builder = builder.json(&body);
        }
        let response = builder.send().await.expect("request");
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, value)
    }

    async fn ok(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Value {
        let (status, value) = self.request(method.clone(), path, token, body).await;
        assert!(status.is_success(), "{method} {path} -> {status} {value}");
        value
    }

    async fn agent_get(&self, path: &str, token: &str) -> Value {
        self.ok(Method::GET, path, Some(token), None).await
    }

    async fn create_work(&self, name: &str, extra: Value) -> Value {
        let mut body =
            json!({ "name": name, "brief": "约定", "reviewers": 1, "workers": 1, "sources": 1 });
        if let (Some(target), Some(extra_obj)) = (body.as_object_mut(), extra.as_object()) {
            for (key, value) in extra_obj {
                target.insert(key.clone(), value.clone());
            }
        }
        let path = "/api/agent/works";
        self.ok(Method::POST, path, Some(&self.admin), Some(body))
            .await["work"]
            .clone()
    }

    async fn invite(&self, work_id: &str, seat_id: &str) -> String {
        let value = self
            .ok(
                Method::POST,
                &format!("/api/agent/invitations?workId={work_id}"),
                Some(&self.admin),
                Some(json!({ "seatId": seat_id })),
            )
            .await;
        value["invite"].as_str().unwrap().to_string()
    }

    async fn join(&self, work: &Value, seat_id: &str, name: &str) -> (String, Value) {
        let invite = self.invite(work["id"].as_str().unwrap(), seat_id).await;
        let value = self
            .ok(
                Method::POST,
                "/api/agent/claim",
                None,
                Some(json!({ "invite": invite, "seatId": seat_id, "name": name })),
            )
            .await;
        (value["token"].as_str().unwrap().to_string(), value)
    }
}

#[tokio::test]
async fn public_share_quota_range_etag_and_host_protection() {
    let f = Fixture::new(&[
        ("INBOX_MAX_BYTES", "12"),
        ("INBOX_MAX_FILES", "3"),
        ("SHARED_MAX_BYTES", "100"),
        ("SHARED_MAX_FILES", "2"),
        ("PUBLIC_UPLOAD_RATE_MAX", "100"),
    ])
    .await;
    let info = f.ok(Method::GET, "/api/info", None, None).await;
    assert_eq!(info["storage"]["limits"]["inboxMaxBytes"], 12);
    assert_eq!(info["storage"]["inbox"]["files"], 0);

    let put = |path: &str, body: &'static str| {
        let client = f.client.clone();
        let base = f.base.clone();
        let path = path.to_string();
        async move {
            client
                .put(format!("{base}{path}"))
                .body(body)
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(
        put("/api/inbox?name=a.txt", "hello").await,
        StatusCode::CREATED
    );
    assert_eq!(
        put("/api/inbox?name=b.txt", "world").await,
        StatusCode::CREATED
    );
    assert_eq!(
        put("/api/inbox?name=c.txt", "12345").await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let inbox = f.ok(Method::GET, "/api/inbox", None, None).await;
    assert_eq!(inbox["files"].as_array().unwrap().len(), 2);
    // Set old mtime and clean up.
    let old_path = f.dir.join("inbox").join("a.txt");
    let old_time = std::time::SystemTime::now() - Duration::from_secs(40 * 86400);
    std::fs::File::options()
        .write(true)
        .open(&old_path)
        .unwrap()
        .set_modified(old_time)
        .unwrap();
    let cleaned = f
        .ok(Method::DELETE, "/api/inbox?olderThanDays=30", None, None)
        .await;
    assert_eq!(cleaned["removed"], 1);
    assert_eq!(cleaned["bytes"], 5);
    assert!(!old_path.exists());

    assert_eq!(
        put("/api/files?name=range.txt", "hello world").await,
        StatusCode::CREATED
    );
    assert_eq!(
        put("/api/files?name=two.txt", "x").await,
        StatusCode::CREATED
    );
    assert_eq!(
        put("/api/files?name=three.txt", "x").await,
        StatusCode::CONFLICT
    );
    let full = f
        .client
        .get(format!("{}/download/range.txt", f.base))
        .send()
        .await
        .unwrap();
    assert_eq!(full.status(), StatusCode::OK);
    let partial = f
        .client
        .get(format!("{}/download/range.txt", f.base))
        .header("Range", "bytes=0-4")
        .send()
        .await
        .unwrap();
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        partial
            .headers()
            .get("content-range")
            .unwrap()
            .to_str()
            .unwrap(),
        "bytes 0-4/11"
    );
    assert_eq!(partial.text().await.unwrap(), "hello");
    let bad = f
        .client
        .get(format!("{}/download/range.txt", f.base))
        .header("Range", "bytes=50-60")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    let head = f
        .client
        .head(format!("{}/download/range.txt", f.base))
        .send()
        .await
        .unwrap();
    assert_eq!(
        head.headers()
            .get("content-length")
            .unwrap()
            .to_str()
            .unwrap(),
        "11"
    );
    assert!(head.bytes().await.unwrap().is_empty());

    let css = f
        .client
        .get(format!("{}/style.css", f.base))
        .send()
        .await
        .unwrap();
    let etag = css
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let cached = f
        .client
        .get(format!("{}/style.css", f.base))
        .header("If-None-Match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);

    // Host / Origin spoofing against local-only endpoints.
    let spoof_host = f
        .client
        .get(format!("{}/api/info", f.base))
        .header("Host", "evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(spoof_host.status(), StatusCode::FORBIDDEN);
    let spoof_origin = f
        .client
        .get(format!("{}/api/info", f.base))
        .header("Origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(spoof_origin.status(), StatusCode::FORBIDDEN);
    // Public texts
    let posted = f
        .ok(
            Method::POST,
            "/api/texts",
            None,
            Some(json!({ "text": "hello board" })),
        )
        .await;
    assert!(posted["entry"]["id"].is_string());
    let texts = f.ok(Method::GET, "/api/texts", None, None).await;
    assert_eq!(texts["texts"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn auth_human_seat_isolation_and_work_files() {
    let f = Fixture::new(&[]).await;
    let admin_work = f.create_work("工作 A", json!({})).await;
    assert_eq!(admin_work["seats"][0]["id"], "human");
    assert_eq!(admin_work["seats"][0]["member"]["name"], "管理员");
    let work_id = admin_work["id"].as_str().unwrap().to_string();
    let (decision, claimed) = f.join(&admin_work, "decision", "决策助手").await;
    assert_eq!(claimed["identity"]["role"], "decision");
    assert_eq!(claimed["identity"]["workId"], work_id);
    let member_me = f.agent_get("/api/agent/me", &decision).await;
    assert!(member_me["work"]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .all(|seat| seat["id"] != "human"));
    let (worker, _) = f.join(&admin_work, "worker-1", "执行助手").await;
    // duplicate name rejected
    let invite2 = f.invite(&work_id, "reviewer-1").await;
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/claim",
            None,
            Some(json!({ "invite": invite2, "seatId": "reviewer-1", "name": "执行助手" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // duplicate work name
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/works",
            Some(&f.admin),
            Some(json!({ "name": "工作 a", "reviewers": 1, "workers": 1 })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // create task and upload a file
    let created = f.ok(Method::POST, "/api/agent/tasks", Some(&decision), Some(json!({ "title": "文件任务", "detail": "说明", "owner": "worker-1", "reviewers": [] }))).await;
    let task_id = created["task"]["id"].as_str().unwrap().to_string();
    let upload = f
        .client
        .put(format!(
            "{}/api/agent/files?name={}&taskId={}",
            f.base, "报告.txt", task_id
        ))
        .header("Authorization", format!("Bearer {worker}"))
        .header("Content-Type", "application/octet-stream")
        .body("hello work file")
        .send()
        .await
        .unwrap();
    assert_eq!(upload.status(), StatusCode::CREATED);
    let uploaded: Value = upload.json().await.unwrap();
    assert_eq!(uploaded["file"]["name"], "报告.txt");
    assert_eq!(uploaded["file"]["bytes"], 15);
    let download_url = uploaded["file"]["downloadUrl"]
        .as_str()
        .unwrap()
        .to_string();
    let raw = f
        .client
        .get(format!("{}{}", f.base, download_url))
        .send()
        .await
        .unwrap();
    assert_eq!(raw.status(), StatusCode::OK);
    assert_eq!(raw.text().await.unwrap(), "hello work file");
    let partial = f
        .client
        .get(format!("{}{}", f.base, download_url))
        .header("Range", "bytes=0-4")
        .send()
        .await
        .unwrap();
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(partial.text().await.unwrap(), "hello");
    let tampered = download_url.replace("sig=", "sig=0");
    assert_eq!(
        f.client
            .get(format!("{}{}", f.base, tampered))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let files = f.agent_get("/api/agent/files", &worker).await;
    assert_eq!(files["files"].as_array().unwrap().len(), 1);
    let task_detail = f
        .agent_get(&format!("/api/agent/tasks?id={task_id}"), &decision)
        .await;
    assert_eq!(task_detail["task"]["files"].as_array().unwrap().len(), 1);
    // source seat cannot upload
    let (source, _) = f.join(&admin_work, "source-1", "资料助手").await;
    let forbidden = f
        .client
        .put(format!("{}/api/agent/files?name=x.txt", f.base))
        .header("Authorization", format!("Bearer {source}"))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    // chat: human multi mention + intents
    let sent = f
        .ok(
            Method::POST,
            &format!("/api/agent/chat?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "text": "@worker-1 @执行 @decision 请评估", "intent": "execute" })),
        )
        .await;
    assert_eq!(sent["message"]["author"]["role"], "human");
    assert_eq!(sent["message"]["intent"], "execute");
    let mentions = sent["message"]["mentions"].as_array().unwrap();
    assert!(mentions.iter().any(|v| v == "worker-1"));
    assert!(mentions.iter().any(|v| v == "decision"));
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/chat",
            Some(&worker),
            Some(json!({ "text": "收到", "intent": "execute" })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let reply = f
        .ok(
            Method::POST,
            "/api/agent/chat",
            Some(&worker),
            Some(json!({ "text": "@decision 需要确认字段", "intent": "ask" })),
        )
        .await;
    assert!(reply["message"]["mentions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "decision"));
    let history = f.agent_get("/api/agent/chat", &decision).await;
    assert_eq!(history["total"], 2);
    // revoke worker token -> immediately invalid
    let member_id = claimed_member_id(&f.agent_get("/api/agent/me", &worker).await);
    let revoked = f
        .ok(
            Method::POST,
            &format!("/api/agent/revoke?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "seatId": "worker-1", "memberId": member_id })),
        )
        .await;
    assert!(revoked["work"].is_object());
    let (status, _) = f
        .request(Method::GET, "/api/agent/me", Some(&worker), None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

fn claimed_member_id(me: &Value) -> String {
    me["identity"]["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn task_workflow_review_and_control() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "流程",
            json!({ "reviewers": 1, "workers": 1, "sources": 0 }),
        )
        .await;
    let work_id = work["id"].as_str().unwrap().to_string();
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let (reviewer, _) = f.join(&work, "reviewer-1", "评审").await;
    let created = f.ok(Method::POST, "/api/agent/tasks", Some(&decision), Some(json!({ "title": "任务一", "detail": "细节", "owner": "worker-1", "reviewers": ["reviewer-1"] }))).await;
    let task = &created["task"];
    let id = task["id"].as_str().unwrap().to_string();
    assert_eq!(task["status"], "pending");
    // worker starts and posts progress
    let updated = f.ok(Method::POST, "/api/agent/tasks/update", Some(&worker), Some(json!({ "id": id, "round": 1, "append": { "type": "progress", "text": "正在处理" } }))).await;
    assert_eq!(updated["task"]["eventCount"], 1);
    let started = f.ok(Method::POST, "/api/agent/tasks/update", Some(&worker), Some(json!({ "id": id, "status": "in_progress", "append": { "type": "note", "text": "开始" } }))).await;
    assert_eq!(started["task"]["status"], "in_progress");
    let reported = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": id, "round": 1, "append": { "type": "report", "text": "已完成" } })),
        )
        .await;
    assert_eq!(reported["task"]["status"], "review");
    // review requires verdict
    let (status, _) = f.request(Method::POST, "/api/agent/tasks/update", Some(&reviewer), Some(json!({ "id": id, "round": 1, "append": { "type": "review", "text": "看过了", "verdict": "approve" } }))).await;
    assert!(status.is_success(), "review status {status}");
    let detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &decision)
        .await;
    assert_eq!(detail["task"]["status"], "decision");
    let decided = f.ok(Method::POST, "/api/agent/tasks/update", Some(&decision), Some(json!({ "id": id, "round": 1, "append": { "type": "decision", "text": "通过", "verdict": "accept" } }))).await;
    assert_eq!(decided["task"]["status"], "done");
    // pagination tail
    let paged = f
        .agent_get(&format!("/api/agent/tasks?id={id}&tail=2"), &decision)
        .await;
    assert_eq!(paged["task"]["events"].as_array().unwrap().len(), 2);
    assert_eq!(paged["task"]["eventCount"], 6);
    // create second task and pause/resume/close
    let second = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "任务二", "owner": "worker-1", "reviewers": [] })),
        )
        .await;
    let id2 = second["task"]["id"].as_str().unwrap().to_string();
    let paused = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "id": id2, "action": "pause" })),
        )
        .await;
    assert_eq!(paused["task"]["status"], "paused");
    let blocked = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": id2, "round": 1, "append": { "type": "note", "text": "x" } })),
        )
        .await;
    assert_eq!(blocked.0, StatusCode::CONFLICT);
    let resumed = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "id": id2, "action": "resume" })),
        )
        .await;
    assert_eq!(resumed["task"]["status"], "pending");
    let closed = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "id": id2, "action": "close" })),
        )
        .await;
    assert_eq!(closed["task"]["status"], "closed");
    // doc includes task context
    let doc = f
        .ok(
            Method::GET,
            &format!("/agent/doc?taskId={id}"),
            Some(&worker),
            None,
        )
        .await;
    assert!(doc.as_str().unwrap().contains("任务一"));
}

#[tokio::test]
async fn presence_heartbeat_and_sse() {
    let f = Fixture::new(&[("PRESENCE_TTL_MS", "400")]).await;
    let work = f.create_work("在线", json!({})).await;
    let work_id = work["id"].as_str().unwrap().to_string();
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let works = f.agent_get("/api/agent/works", &f.admin).await;
    let seat = works["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == work_id)
        .unwrap()["seats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "worker-1")
        .unwrap()
        .clone();
    assert_eq!(seat["member"]["presence"]["online"], false);
    let beat = f.agent_get("/api/agent/heartbeat", &worker).await;
    assert_eq!(beat["ttlMs"], 400);
    let works = f.agent_get("/api/agent/works", &f.admin).await;
    let online = works["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == work_id)
        .unwrap()["seats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "worker-1")
        .unwrap()["member"]["presence"]["online"]
        .clone();
    assert_eq!(online, true);
    tokio::time::sleep(Duration::from_millis(550)).await;
    let works = f.agent_get("/api/agent/works", &f.admin).await;
    let offline = works["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == work_id)
        .unwrap()["seats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "worker-1")
        .unwrap()["member"]["presence"]["online"]
        .clone();
    assert_eq!(offline, false);

    // SSE: connect with token and receive ready event.
    let mut response = f
        .client
        .get(format!("{}/api/agent/events", f.base))
        .header("Authorization", format!("Bearer {worker}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut text = String::new();
    for _ in 0..20 {
        if text.contains("\"type\":\"ready\"") {
            break;
        }
        let chunk = tokio::time::timeout(Duration::from_secs(2), response.chunk())
            .await
            .unwrap()
            .unwrap();
        if let Some(chunk) = chunk {
            text.push_str(&String::from_utf8_lossy(&chunk));
        }
    }
    assert!(text.contains("\"type\":\"ready\""), "sse output: {text}");
    // trigger a work update notification while connected
    let updated = f
        .ok(
            Method::POST,
            &format!("/api/agent/works/update?workId={work_id}"),
            Some(&f.admin),
            Some(json!({ "brief": "更新约定" })),
        )
        .await;
    assert!(updated["work"].is_object());
    for _ in 0..10 {
        if text.contains("\"type\":\"work\"") {
            break;
        }
        let chunk = match tokio::time::timeout(Duration::from_secs(1), response.chunk()).await {
            Ok(Ok(Some(chunk))) => Some(chunk),
            _ => None,
        };
        if let Some(chunk) = chunk {
            text.push_str(&String::from_utf8_lossy(&chunk));
        }
    }
    assert!(
        text.contains("\"type\":\"work\""),
        "sse update missing: {text}"
    );
}

#[tokio::test]
async fn cli_agent_join_chat_upload_download_and_errors() {
    let f = Fixture::new(&[]).await;
    let work = f.create_work("CLI", json!({})).await;
    let work_id = work["id"].as_str().unwrap().to_string();
    let invite = f.invite(&work_id, "decision").await;
    let profile = f.dir.join("agent-profile.json");
    let output = Command::new(BIN)
        .args([
            "agent",
            "--profile",
            profile.to_str().unwrap(),
            "join",
            &f.base,
        ])
        .env("AGENT_INVITE", &invite)
        .env("AGENT_SEAT", "decision")
        .env("AGENT_NAME", "CLI决策")
        .current_dir(&f.dir)
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "join failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let profile_text = std::fs::read_to_string(&profile).unwrap();
    let profile_json: Value = serde_json::from_str(&profile_text).unwrap();
    assert_eq!(profile_json["identity"]["workId"], work_id);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let me = Command::new(BIN)
        .args(["agent", "--profile", profile.to_str().unwrap(), "me"])
        .output()
        .await
        .unwrap();
    assert!(
        me.status.success(),
        "{}",
        String::from_utf8_lossy(&me.stderr)
    );
    let heartbeat = Command::new(BIN)
        .args(["agent", "--profile", profile.to_str().unwrap(), "heartbeat"])
        .output()
        .await
        .unwrap();
    assert!(heartbeat.status.success());
    // upload + download stream
    let local = f.dir.join("payload.bin");
    std::fs::write(&local, b"hello cli streaming").unwrap();
    let upload = Command::new(BIN)
        .args([
            "agent",
            "--profile",
            profile.to_str().unwrap(),
            "upload",
            local.to_str().unwrap(),
            "blob.bin",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        upload.status.success(),
        "{}",
        String::from_utf8_lossy(&upload.stderr)
    );
    let download = f.dir.join("downloaded.bin");
    let download_out = Command::new(BIN)
        .args([
            "agent",
            "--profile",
            profile.to_str().unwrap(),
            "download",
            "blob.bin",
            download.to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(
        download_out.status.success(),
        "{}",
        String::from_utf8_lossy(&download_out.stderr)
    );
    assert_eq!(std::fs::read(&download).unwrap(), b"hello cli streaming");
    // chat-send via stdin
    let mut child = Command::new(BIN)
        .args(["agent", "--profile", profile.to_str().unwrap(), "chat-send"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use tokio::io::AsyncWriteExt;
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all("{\"text\":\"@worker-1 你好\",\"intent\":\"ask\"}".as_bytes())
        .await
        .unwrap();
    drop(stdin);
    let chat_out = child.wait_with_output().await.unwrap();
    assert!(
        chat_out.status.success(),
        "{}",
        String::from_utf8_lossy(&chat_out.stderr)
    );
    let chat_text = String::from_utf8_lossy(&chat_out.stdout);
    assert!(chat_text.contains("worker-1"));
    // invalid command reports status code
    let bad = Command::new(BIN)
        .args([
            "agent",
            "--profile",
            profile.to_str().unwrap(),
            "task",
            "missing",
        ])
        .output()
        .await
        .unwrap();
    assert!(!bad.status.success());
}

#[tokio::test]
async fn backup_and_migrate_node_data() {
    // Legacy data fixture
    let source = tempfile::tempdir().unwrap();
    let data = source.path().join("data");
    let work_id = "11111111-1111-4111-8111-111111111111";
    let work_dir = data.join("works").join(work_id);
    std::fs::create_dir_all(work_dir.join("events")).unwrap();
    std::fs::create_dir_all(work_dir.join("files")).unwrap();
    std::fs::write(work_dir.join("files").join("f.txt"), b"legacy file").unwrap();
    std::fs::write(work_dir.join("work.json"), serde_json::to_vec(&json!({
        "version": 3, "id": work_id, "name": "旧 Work", "brief": "旧约定", "archived": false,
        "createdAt": "2026-12-01T00:00:00.000Z", "updatedAt": "2026-12-01T00:00:00.000Z",
        "invitations": [],
        "seats": [
            { "id": "decision", "role": "decision", "label": "决策", "member": { "id": "m1", "name": "旧决策", "role": "decision", "seatId": "decision", "claimedAt": "2026-12-01T00:00:00.000Z", "tokenHash": "00" } },
            { "id": "worker-1", "role": "worker", "label": "执行 1", "member": null }
        ],
        "tasks": [
            { "id": "22222222-2222-4222-8222-222222222222", "workId": work_id, "title": "旧任务", "detail": "旧说明", "priority": "normal", "owner": "worker-1", "reviewers": [], "requester": "旧决策", "requesterId": "m1", "status": "in_progress", "round": 1, "createdAt": "2026-12-01T00:00:00.000Z", "updatedAt": "2026-12-01T00:00:00.000Z", "eventCount": 1 }
        ]
    })).unwrap()).unwrap();
    std::fs::write(work_dir.join("events").join("22222222-2222-4222-8222-222222222222.jsonl"),
        "{\"id\":\"e1\",\"memberId\":\"m1\",\"author\":\"旧决策\",\"role\":\"decision\",\"seatId\":\"decision\",\"round\":1,\"type\":\"note\",\"text\":\"旧记录\",\"createdAt\":\"2026-12-01T01:00:00.000Z\"}\n").unwrap();
    std::fs::write(work_dir.join("files.json"), serde_json::to_vec(&json!({
        "files": { "f.txt": { "bytes": 11, "sha256": "x", "uploadedAt": "2026-12-01T00:00:00.000Z", "uploadedBy": {"id":"m1","name":"旧决策"}, "taskId": null } }
    })).unwrap()).unwrap();
    std::fs::write(work_dir.join("chat.jsonl"), "{\"id\":\"c1\",\"workId\":\"11111111-1111-4111-8111-111111111111\",\"author\":{\"id\":\"admin\",\"name\":\"管理员\",\"role\":\"human\",\"seatId\":\"human\"},\"text\":\"旧聊天\",\"mentions\":[],\"intent\":\"ask\",\"createdAt\":\"2026-12-01T02:00:00.000Z\"}\n").unwrap();
    std::fs::write(
        data.join("shared-texts.json"),
        "[{\"id\":\"t1\",\"text\":\"旧文字\",\"createdAt\":\"2026-12-01T00:00:00.000Z\"}]",
    )
    .unwrap();
    std::fs::write(
        data.join("agent-admin.key"),
        "legacy-admin-key-0123456789abcdef\n",
    )
    .unwrap();

    // Migrate into a fresh app dir
    let target = tempfile::tempdir().unwrap();
    let env_home = target.path();
    let migrated = Command::new(BIN)
        .arg("migrate-node-data")
        .arg(source.path())
        .env("LAN_FILE_SHARE_HOME", env_home)
        .output()
        .await
        .unwrap();
    assert!(
        migrated.status.success(),
        "migrate failed: {}",
        String::from_utf8_lossy(&migrated.stderr)
    );
    let summary: Value = serde_json::from_slice(&migrated.stdout).unwrap();
    assert_eq!(summary["works"], 1);
    assert_eq!(summary["tasks"], 1);
    assert_eq!(summary["events"], 1);
    assert_eq!(summary["files"], 1);
    assert_eq!(summary["chat"], 1);
    assert_eq!(summary["texts"], 1);
    assert!(env_home.join("data/state.db").exists());

    // Start the migrated app and verify data via API
    let start = SERVER_START.lock().await;
    let port = free_port();
    let base = format!("http://127.0.0.1:{port}");
    let mut child = Command::new(BIN)
        .arg("serve")
        .current_dir(env_home)
        .env("LAN_FILE_SHARE_HOME", env_home)
        .env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = Client::new();
    wait_for_server(&client, &base, &mut child).await;
    drop(start);
    let works = client
        .get(format!("{base}/api/agent/works"))
        .header("Authorization", "Bearer legacy-admin-key-0123456789abcdef")
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(works["works"][0]["name"], "旧 Work");
    let texts = client
        .get(format!("{base}/api/texts"))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(texts["texts"][0]["text"], "旧文字");
    let _ = child.start_kill();

    // Backup migrated data
    let backup_dir = tempfile::tempdir().unwrap();
    let backup = Command::new(BIN)
        .arg("backup")
        .env("LAN_FILE_SHARE_HOME", env_home)
        .env("BACKUP_DIR", backup_dir.path())
        .output()
        .await
        .unwrap();
    assert!(
        backup.status.success(),
        "backup failed: {}",
        String::from_utf8_lossy(&backup.stderr)
    );
    let entries: Vec<_> = std::fs::read_dir(backup_dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(entries.len(), 1);
    let backup_path = entries[0].path();
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(backup_path.join("manifest.json")).unwrap())
            .unwrap();
    assert!(manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["path"] == "data/state.db"));
    assert!(backup_path.join("data/state.db").exists());
}

#[tokio::test]
async fn multi_reviewer_round_material_and_edit_delete() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "多评审",
            json!({ "reviewers": 2, "workers": 1, "sources": 1 }),
        )
        .await;
    let work_id = work["id"].as_str().unwrap().to_string();
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let (r1, _) = f.join(&work, "reviewer-1", "评审一").await;
    let (r2, _) = f.join(&work, "reviewer-2", "评审二").await;
    let (source, _) = f.join(&work, "source-1", "资料员").await;
    let created = f.ok(Method::POST, "/api/agent/tasks", Some(&decision), Some(json!({ "title": "多评审任务", "owner": "worker-1", "reviewers": ["reviewer-1", "reviewer-2"] }))).await;
    let id = created["task"]["id"].as_str().unwrap().to_string();
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": id, "status": "in_progress" })),
    )
    .await;
    // request material and answer
    let requested = f.ok(Method::POST, "/api/agent/tasks/update", Some(&r1), Some(json!({ "id": id, "append": { "type": "request", "text": "需要接口文档", "target": "source-1" } }))).await;
    let request_id = requested["task"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "request")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let source_view = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &source)
        .await;
    assert!(source_view["task"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a == "material"));
    let answered = f.ok(Method::POST, "/api/agent/tasks/update", Some(&source), Some(json!({ "id": id, "append": { "type": "material", "text": "文档已附", "replyTo": request_id } }))).await;
    assert_eq!(answered["task"]["openRequests"], 0);
    // worker reports -> both reviewers needed
    let reported = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": id, "round": 1, "append": { "type": "report", "text": "报告" } })),
        )
        .await;
    assert_eq!(reported["task"]["status"], "review");
    let rv1 = f.ok(Method::POST, "/api/agent/tasks/update", Some(&r1), Some(json!({ "id": id, "round": 1, "append": { "type": "review", "text": "建议修改", "verdict": "changes" } }))).await;
    assert_eq!(rv1["task"]["status"], "review");
    let rv2 = f.ok(Method::POST, "/api/agent/tasks/update", Some(&r2), Some(json!({ "id": id, "round": 1, "append": { "type": "review", "text": "通过", "verdict": "approve" } }))).await;
    assert_eq!(rv2["task"]["status"], "decision");
    let revised = f.ok(Method::POST, "/api/agent/tasks/update", Some(&decision), Some(json!({ "id": id, "round": 1, "append": { "type": "decision", "text": "退回修改", "verdict": "revise" } }))).await;
    assert_eq!(revised["task"]["status"], "in_progress");
    assert_eq!(revised["task"]["round"], 2);
    // edits by decision, forbidden by worker
    let edited = f.ok(Method::POST, "/api/agent/tasks/update", Some(&decision), Some(json!({ "id": id, "title": "新标题", "priority": "high", "owner": "worker-1", "reviewers": ["reviewer-2"] }))).await;
    assert_eq!(edited["task"]["title"], "新标题");
    assert_eq!(edited["task"]["priority"], "high");
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": id, "title": "伪造" })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // concurrent progress updates
    let mut handles = Vec::new();
    for index in 0..6 {
        let client = f.client.clone();
        let token = worker.clone();
        let base = f.base.clone();
        let id2 = id.clone();
        handles.push(tokio::spawn(async move {
            client.post(format!("{base}/api/agent/tasks/update"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&json!({ "id": id2, "append": { "type": "progress", "text": format!("并发 {index}") } }))
                .send().await.unwrap().status()
        }));
    }
    for handle in handles {
        assert_eq!(handle.await.unwrap(), StatusCode::OK);
    }
    let detail = f
        .agent_get(&format!("/api/agent/tasks?id={id}"), &decision)
        .await;
    let count = detail["task"]["eventCount"].as_i64().unwrap();
    assert_eq!(
        count as usize,
        detail["task"]["events"].as_array().unwrap().len()
    );
    assert_eq!(count, 14);
    // archive read-only then delete task
    f.ok(
        Method::POST,
        &format!("/api/agent/works/update?workId={work_id}"),
        Some(&f.admin),
        Some(json!({ "archived": true })),
    )
    .await;
    let blocked = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": id, "append": { "type": "note", "text": "x" } })),
        )
        .await;
    assert_eq!(blocked.0, StatusCode::CONFLICT);
    f.ok(
        Method::POST,
        &format!("/api/agent/works/update?workId={work_id}"),
        Some(&f.admin),
        Some(json!({ "archived": false })),
    )
    .await;
    let deleted = f
        .ok(
            Method::DELETE,
            &format!("/api/agent/tasks?workId={work_id}&id={id}"),
            Some(&f.admin),
            None,
        )
        .await;
    assert_eq!(deleted["id"], id);
}

#[tokio::test]
async fn work_file_quota_cleans_up_without_temp_leaks() {
    let f = Fixture::new(&[("WORK_FILE_MAX_BYTES", "10"), ("WORK_FILE_MAX_COUNT", "2")]).await;
    let work = f.create_work("配额", json!({})).await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let upload = |name: &str, body: String| {
        let client = f.client.clone();
        let base = f.base.clone();
        let token = worker.clone();
        let name = name.to_string();
        async move {
            client
                .put(format!("{base}/api/agent/files?name={name}"))
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/octet-stream")
                .body(body)
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(
        upload("a.txt", "12345678".into()).await,
        StatusCode::CREATED
    );
    assert_eq!(
        upload("b.txt", "12345".into()).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(upload("c.txt", "1".into()).await, StatusCode::CREATED);
    assert_eq!(upload("d.txt", "1".into()).await, StatusCode::CONFLICT);
    let tmp_entries: Vec<_> = std::fs::read_dir(f.dir.join("data").join("tmp"))
        .unwrap()
        .collect();
    assert!(
        tmp_entries.is_empty(),
        "temp files left behind: {tmp_entries:?}"
    );
    let files = f.agent_get("/api/agent/files", &worker).await;
    assert_eq!(files["files"].as_array().unwrap().len(), 2);
    assert_eq!(files["usage"]["bytes"], 9);
}

#[tokio::test]
async fn long_task_work_report_and_admin_complete() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "长任务",
            json!({
                "mode": "long_task",
                "workers": 2,
                "reviewers": 0,
                "sources": 0,
                "relay": {"defaultOn": true, "windowMinutes": 120, "checkpointIntervalMin": 10, "leaseMinutes": 15}
            }),
        )
        .await;
    assert_eq!(work["mode"], "long_task");
    assert_eq!(work["relay"]["defaultOn"], true);
    assert_eq!(work["relay"]["windowMinutes"], 120);
    let wid = work["id"].as_str().unwrap().to_string();
    let tid = work["longTaskId"].as_str().unwrap().to_string();
    let seats: Vec<&str> = work["seats"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|seat| seat["role"] != "human")
        .map(|seat| seat["id"].as_str().unwrap())
        .collect();
    assert_eq!(seats, vec!["worker-1", "worker-2"]);
    assert!(work["seats"]
        .as_array()
        .unwrap()
        .iter()
        .all(|seat| seat["role"] != "decision"));

    let (w1, _) = f.join(&work, "worker-1", "一号").await;
    let (w2, _) = f.join(&work, "worker-2", "二号").await;

    let tasks = f.agent_get("/api/agent/tasks", &w1).await;
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1);
    let task = &tasks["tasks"][0];
    assert_eq!(task["id"].as_str().unwrap(), tid);
    assert_eq!(task["status"], "pending");
    assert_eq!(task["reviewers"], json!([]));
    assert_eq!(task["relay"]["on"], true);
    assert_eq!(task["relay"]["state"], "idle");

    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks",
            Some(&w1),
            Some(json!({ "title": "另一个", "owner": "worker-1", "reviewers": [] })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&w1),
            Some(json!({ "id": tid, "append": { "type": "progress", "text": "抢跑" } })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    f.ok(
        Method::POST,
        "/api/agent/tasks/relay",
        Some(&w1),
        Some(json!({ "id": tid, "action": "take", "verify": "ok" })),
    )
    .await;
    // The legacy take still works. Progress and final delivery now require the checklist.
    let mut step = f.agent_get("/api/agent/next", &w1).await;
    for (action, fields) in [
        (
            "create_plan",
            json!({"items":[{"title":"第一步","acceptance":"有结果"}]}),
        ),
        (
            "save_progress",
            json!({"result":"做了第一步","next":"验收"}),
        ),
        (
            "finish_item",
            json!({"result":"有结果","evidence":"已核对"}),
        ),
        ("finish", json!({"report":"完成"})),
    ] {
        let request = checklist::body(&step, action, fields);
        step = f
            .ok(Method::POST, "/api/agent/action", Some(&w1), Some(request))
            .await;
    }
    let reported = f
        .agent_get(&format!("/api/agent/tasks?id={tid}"), &w1)
        .await;
    assert_eq!(reported["task"]["status"], "done");
    assert_eq!(reported["task"]["relay"]["state"], "done");
    assert_eq!(reported["task"]["actions"], json!([]));

    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(&w2),
            Some(json!({ "id": tid, "action": "take" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let work2 = f
        .create_work(
            "长任务二",
            json!({ "mode": "long_task", "workers": 1, "reviewers": 0, "sources": 0 }),
        )
        .await;
    let work2_id = work2["id"].as_str().unwrap().to_string();
    let tid2 = work2["longTaskId"].as_str().unwrap().to_string();
    let completed = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/control?workId={work2_id}"),
            Some(&f.admin),
            Some(json!({ "id": tid2, "action": "complete", "note": "已由人工交付" })),
        )
        .await;
    assert_eq!(completed["task"]["status"], "done");
    let relay = f
        .agent_get(
            &format!("/api/agent/tasks/relay?id={tid2}&workId={work2_id}"),
            &f.admin,
        )
        .await;
    assert_eq!(relay["relay"]["state"], "done");

    let (status, _) = f
        .request(
            Method::POST,
            &format!("/api/agent/works/update?workId={wid}"),
            Some(&f.admin),
            Some(json!({ "mode": "collab" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = f
        .request(
            Method::POST,
            &format!("/api/agent/tasks/relay?workId={wid}"),
            Some(&f.admin),
            Some(json!({ "id": tid, "action": "disable" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn long_task_lease_cold_start_and_concurrency() {
    let f = Fixture::new(&[("RELAY_LEASE_MS", "250"), ("RELAY_TAKEOVER_GRACE_MS", "0")]).await;
    let work = f
        .create_work(
            "长任务并发",
            json!({ "mode": "long_task", "workers": 3, "reviewers": 0, "sources": 0 }),
        )
        .await;
    let wid = work["id"].as_str().unwrap().to_string();
    let tid = work["longTaskId"].as_str().unwrap().to_string();
    let (w1, _) = f.join(&work, "worker-1", "一号").await;
    let (w2, _) = f.join(&work, "worker-2", "二号").await;
    let (w3, _) = f.join(&work, "worker-3", "三号").await;

    let tokens = [w1.clone(), w2.clone(), w3.clone()];
    let mut handles = Vec::new();
    for token in tokens.iter() {
        let client = f.client.clone();
        let base = f.base.clone();
        let token = token.clone();
        let id = tid.clone();
        handles.push(tokio::spawn(async move {
            let response = client
                .post(format!("{base}/api/agent/tasks/relay"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&json!({ "id": id, "action": "take", "verify": "ok" }))
                .send()
                .await
                .unwrap();
            let status = response.status();
            let value: Value = response.json().await.unwrap_or(Value::Null);
            (status, value)
        }));
    }
    let mut winner = 0usize;
    let mut winners = 0;
    let mut conflicts = 0;
    for handle in handles {
        let (status, value) = handle.await.unwrap();
        if status.is_success() {
            winners += 1;
            let holder = value["relay"]["holder"].as_str().unwrap();
            winner = ["worker-1", "worker-2", "worker-3"]
                .iter()
                .position(|seat| *seat == holder)
                .unwrap();
            assert_eq!(value["relay"]["leg"], 1);
        } else {
            assert_eq!(status, StatusCode::CONFLICT);
            conflicts += 1;
        }
    }
    assert_eq!(winners, 1);
    assert_eq!(conflicts, 2);

    let other = (0..3).find(|index| *index != winner).unwrap();
    let third = (0..3)
        .find(|index| *index != winner && *index != other)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (status, body) = f
        .request(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(&tokens[other]),
            Some(json!({ "id": tid, "action": "take", "verify": "ok" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let taken = f
        .ok(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(&tokens[other]),
            Some(json!({ "id": tid, "action": "take", "verify": "ok", "note": "已核对现场" })),
        )
        .await;
    assert_eq!(taken["relay"]["leg"], 2);
    assert_eq!(taken["relay"]["coldStart"], true);

    let seats = ["worker-1", "worker-2", "worker-3"];
    let forced = f
        .ok(
            Method::POST,
            &format!("/api/agent/tasks/relay?workId={wid}"),
            Some(&f.admin),
            Some(json!({ "id": tid, "action": "force", "toSeat": seats[third], "note": "换人" })),
        )
        .await;
    assert_eq!(forced["relay"]["holder"], seats[third]);
    assert_eq!(forced["relay"]["leg"], 3);

    let (status, _) = f
        .request(
            Method::POST,
            &format!("/api/agent/tasks/relay?workId={wid}"),
            Some(&f.admin),
            Some(json!({ "id": tid, "action": "force" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&tokens[winner]),
            Some(json!({ "id": tid, "append": { "type": "progress", "text": "旧席位" } })),
        )
        .await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::CONFLICT,
        "{status}"
    );
}

#[tokio::test]
async fn collab_work_rejects_relay_and_keeps_task_flow() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "协作",
            json!({ "reviewers": 1, "workers": 1, "sources": 0 }),
        )
        .await;
    assert_eq!(work["mode"], "collab");
    assert!(work["longTaskId"].is_null());
    let (decision, _) = f.join(&work, "decision", "决策").await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let (reviewer, _) = f.join(&work, "reviewer-1", "评审").await;

    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "x", "owner": "worker-1", "reviewers": ["reviewer-1"], "relay": true })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let created = f
        .ok(
            Method::POST,
            "/api/agent/tasks",
            Some(&decision),
            Some(json!({ "title": "x", "owner": "worker-1", "reviewers": ["reviewer-1"] })),
        )
        .await;
    assert!(created["task"]["relay"].is_null());
    let tid = created["task"]["id"].as_str().unwrap().to_string();
    f.ok(
        Method::POST,
        "/api/agent/tasks/update",
        Some(&worker),
        Some(json!({ "id": tid, "append": { "type": "progress", "text": "直接做" } })),
    )
    .await;
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/tasks/relay",
            Some(&worker),
            Some(json!({ "id": tid, "action": "enable" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = f
        .request(
            Method::GET,
            &format!("/api/agent/tasks/handoff?id={tid}"),
            Some(&worker),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/works",
            Some(&f.admin),
            Some(json!({ "name": "协作2", "relay": { "defaultOn": true } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let reported = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&worker),
            Some(json!({ "id": tid, "append": { "type": "report", "text": "完成" } })),
        )
        .await;
    assert_eq!(reported["task"]["status"], "review");
    let reviewed = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&reviewer),
            Some(json!({ "id": tid, "round": 1, "append": { "type": "review", "text": "通过", "verdict": "approve" } })),
        )
        .await;
    assert_eq!(reviewed["task"]["status"], "decision");
    let decided = f
        .ok(
            Method::POST,
            "/api/agent/tasks/update",
            Some(&decision),
            Some(json!({ "id": tid, "round": 1, "append": { "type": "decision", "text": "接受", "verdict": "accept" } })),
        )
        .await;
    assert_eq!(decided["task"]["status"], "done");
}

#[tokio::test]
async fn long_task_worker_can_update_brief_only() {
    let f = Fixture::new(&[]).await;
    let work = f
        .create_work(
            "长任务约定",
            json!({ "mode": "long_task", "workers": 1, "reviewers": 0, "sources": 0 }),
        )
        .await;
    let (worker, _) = f.join(&work, "worker-1", "执行").await;
    let updated = f
        .ok(
            Method::POST,
            "/api/agent/works/update",
            Some(&worker),
            Some(json!({ "brief": "第一棒补充的约定" })),
        )
        .await;
    assert_eq!(updated["work"]["brief"], "第一棒补充的约定");
    assert_eq!(updated["work"]["briefUpdatedBy"]["name"], "执行");
    let doc = f.ok(Method::GET, "/agent/doc", Some(&worker), None).await;
    assert!(doc.as_str().unwrap().contains("第一棒补充的约定"));

    for body in [
        json!({ "relay": { "windowMinutes": 60 } }),
        json!({ "archived": true }),
        json!({ "mode": "collab" }),
    ] {
        let (status, _) = f
            .request(
                Method::POST,
                "/api/agent/works/update",
                Some(&worker),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    let collab = f
        .create_work(
            "协作约定",
            json!({ "reviewers": 1, "workers": 1, "sources": 0 }),
        )
        .await;
    let (collab_worker, _) = f.join(&collab, "worker-1", "协作执行").await;
    let (status, _) = f
        .request(
            Method::POST,
            "/api/agent/works/update",
            Some(&collab_worker),
            Some(json!({ "brief": "x" })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[path = "cases/checklist.rs"]
mod checklist;

#[path = "cases/collab.rs"]
mod collab;

#[path = "cases/observe.rs"]
mod observe;

#[path = "cases/collab_checklist.rs"]
mod collab_checklist;
#[path = "cases/collab_rounds.rs"]
mod collab_rounds;

#[path = "cases/supervision.rs"]
mod supervision;
