use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Value};
use std::{net::TcpListener, process::Stdio, time::Duration};
use tempfile::TempDir;
use tokio::process::{Child, Command};

const ADMIN: &str = "admin-fixture-key-0123456789abcdef";
const BIN: &str = env!("CARGO_BIN_EXE_lan-file-share");
struct Fixture {
    child: Child,
    base: String,
    _temp: TempDir,
    client: Client,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}
impl Fixture {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let base = format!("http://127.0.0.1:{port}");
        let child = Command::new(BIN)
            .arg("serve")
            .current_dir(&dir)
            .env("LAN_FILE_SHARE_HOME", &dir)
            .env("HOST", "127.0.0.1")
            .env("PORT", port.to_string())
            .env("AGENT_ADMIN_KEY", ADMIN)
            .env("RELAY_TAKEOVER_GRACE_MS", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        for _ in 0..80 {
            if client.get(format!("{base}/agent")).send().await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Self {
            child,
            base,
            _temp: temp,
            client,
        }
    }
    async fn req(
        &self,
        m: Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut q = self.client.request(m, format!("{}{}", self.base, path));
        if !token.is_empty() {
            q = q.header("Authorization", format!("Bearer {token}"));
        }
        if let Some(b) = body {
            q = q.json(&b)
        }
        let r = q.send().await.unwrap();
        let s = r.status();
        let t = r.text().await.unwrap();
        (s, serde_json::from_str(&t).unwrap_or(Value::String(t)))
    }
    async fn ok(&self, m: Method, p: &str, t: &str, b: Option<Value>) -> Value {
        let (s, v) = self.req(m, p, t, b).await;
        assert!(s.is_success(), "{s}: {v}");
        v
    }
    async fn join(&self, w: &Value, seat: &str, name: &str) -> String {
        let i = self
            .ok(
                Method::POST,
                &format!(
                    "/api/agent/invitations?workId={}",
                    w["id"].as_str().unwrap()
                ),
                ADMIN,
                Some(json!({"seatId":seat})),
            )
            .await;
        self.ok(
            Method::POST,
            "/api/agent/claim",
            "",
            Some(json!({"invite":i["invite"],"seatId":seat,"name":name})),
        )
        .await["token"]
            .as_str()
            .unwrap()
            .to_string()
    }
}
#[tokio::test]
async fn relay_settings_brief_and_terminal_handoff_follow_current_work_state() {
    let f = Fixture::new().await;
    let w=f.ok(Method::POST,"/api/agent/works",ADMIN,Some(json!({"name":"接力回归","brief":"旧目标 Alpha","mode":"long_task","workers":2,"reviewers":0,"sources":0,"relay":{"defaultOn":true,"windowMinutes":120,"checkpointIntervalMin":10,"leaseMinutes":15}}))).await["work"].clone();
    let wid = w["id"].as_str().unwrap();
    let tid = w["longTaskId"].as_str().unwrap();
    let a = f.join(&w, "worker-1", "甲").await;
    let b = f.join(&w, "worker-2", "乙").await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/relay",
        &a,
        Some(json!({"id":tid,"action":"take"})),
    )
    .await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/relay",
        &a,
        Some(json!({"id":tid,"action":"drop","note":"空棒交接"})),
    )
    .await;
    f.ok(Method::POST,&format!("/api/agent/works/update?workId={wid}"),ADMIN,Some(json!({"brief":"新目标 Beta","relay":{"defaultOn":true,"windowMinutes":75,"checkpointIntervalMin":7,"leaseMinutes":3}}))).await;
    f.ok(
        Method::POST,
        "/api/agent/tasks/relay",
        &b,
        Some(json!({"id":tid,"action":"take","note":"核对现场"})),
    )
    .await;
    let r = f
        .ok(
            Method::GET,
            &format!("/api/agent/tasks/relay?id={tid}&workId={wid}"),
            &b,
            None,
        )
        .await;
    assert_eq!(r["relay"]["windowMinutes"], 75);
    assert_eq!(r["relay"]["checkpointIntervalMin"], 7);
    assert_eq!(r["relay"]["leaseMinutes"], 3);
    let h = f
        .ok(
            Method::GET,
            &format!("/api/agent/tasks/handoff?id={tid}"),
            &b,
            None,
        )
        .await
        .as_str()
        .unwrap()
        .to_string();
    assert!(h.contains("新目标 Beta"));
    assert!(!h.contains("旧目标 Alpha"));
    f.ok(
        Method::POST,
        &format!("/api/agent/tasks/control?workId={wid}"),
        ADMIN,
        Some(json!({"id":tid,"action":"complete","note":"收尾完成"})),
    )
    .await;
    let h = f
        .ok(
            Method::GET,
            &format!("/api/agent/tasks/handoff?id={tid}"),
            &b,
            None,
        )
        .await
        .as_str()
        .unwrap()
        .to_string();
    assert!(h.contains("长任务已结束") || h.contains("最终结果"));
    assert!(!h.contains("接棒："));
    assert!(!h.contains("冷启动"));
    assert!(!h.contains("## 下一步"));
}
