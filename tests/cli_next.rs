use std::io::Write;
use std::net::TcpListener;
use std::process::{Command, Stdio};

#[test]
fn next_and_action_use_profile_bearer_and_expected_http_contract() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let mut observed = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = std::io::Read::read(&mut stream, &mut buf).unwrap();
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&bytes);
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
            }
            observed.push(String::from_utf8_lossy(&bytes).to_string());
            let body = r#"{"instruction":"do next","nextAction":{"method":"POST","path":"/api/agent/action","body":{"action":"save_progress","version":"v1","requestId":"request-1","assignmentId":"task-1:1","itemId":"T01","result":"","next":""}}}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
        observed
    });

    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile.json");
    std::fs::write(
        &profile,
        format!(
            r#"{{"base":"http://{address}","token":"test-token","identity":{{"workId":"w"}}}}"#
        ),
    )
    .unwrap();
    let bin = env!("CARGO_BIN_EXE_lan-file-share");
    let run = |args: &[&str], input: Option<&str>| {
        let mut child = Command::new(bin)
            .arg("agent")
            .arg("--profile")
            .arg(&profile)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(input) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        child.wait_with_output().unwrap()
    };
    let next = run(&["next"], None);
    assert!(next.status.success());
    let next: serde_json::Value = serde_json::from_slice(&next.stdout).unwrap();
    assert_eq!(next["nextAction"]["method"], "POST");
    assert_eq!(next["nextAction"]["path"], "/api/agent/action");
    assert_eq!(next["nextAction"]["body"]["action"], "save_progress");
    assert!(next["nextAction"]["body"]["version"].is_string());
    assert!(next["nextAction"]["body"]["requestId"].is_string());
    assert!(next["nextAction"]["body"]["assignmentId"].is_string());
    let action = r#"{"action":"save_progress","version":"v1","requestId":"request-1","assignmentId":"task-1:1","itemId":"T01","result":"已核对第一项","next":"继续核对第二项"}"#;
    assert!(run(&["action"], Some(action)).status.success());
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("GET /api/agent/next HTTP/1.1"));
    assert!(requests[1].starts_with("POST /api/agent/action HTTP/1.1"));
    for request in &requests {
        assert!(request
            .to_lowercase()
            .contains("authorization: bearer test-token"));
    }
    let submitted = requests[1].split_once("\r\n\r\n").unwrap().1;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(submitted).unwrap(),
        serde_json::from_str::<serde_json::Value>(action).unwrap()
    );
}
