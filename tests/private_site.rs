use reqwest::header::{HeaderValue, COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use reqwest::{Client, Method, StatusCode};
use ring::pbkdf2;
use std::net::TcpListener;
use std::num::NonZeroU32;
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;
use tokio::process::{Child, Command};

const BIN: &str = env!("CARGO_BIN_EXE_lan-file-share");
const PRIVATE_HOST: &str = "files.example.test";
const PRIVATE_ORIGIN: &str = "https://files.example.test";
const PASSWORD: &str = "correct horse battery staple";
const PBKDF2_ITERATIONS: u32 = 600_000;

struct PrivateServer {
    child: Child,
    base: String,
    client: Client,
    _temp: TempDir,
}

impl Drop for PrivateServer {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind an ephemeral loopback port")
        .local_addr()
        .expect("read ephemeral loopback port")
        .port()
}

fn password_hash(salt: &[u8]) -> String {
    let mut result = [0_u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(PBKDF2_ITERATIONS).expect("nonzero iteration count"),
        salt,
        PASSWORD.as_bytes(),
        &mut result,
    );
    hex::encode(result)
}

async fn wait_for_login_page(server: &mut PrivateServer) {
    for _ in 0..320 {
        if server
            .child
            .try_wait()
            .expect("check private server process")
            .is_some()
        {
            panic!("private test server exited during startup");
        }
        if server
            .request(Method::GET, "/auth/login", None, None)
            .await
            .is_ok_and(|response| response.status() == StatusCode::OK)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("private test server did not become ready");
}

impl PrivateServer {
    async fn new() -> Self {
        let temp = tempfile::tempdir().expect("create isolated private test directory");
        let port = free_port();
        let base = format!("http://127.0.0.1:{port}");
        let config = temp.path().join("private-config.json");
        let salt = "00112233445566778899aabbccddeeff";
        let hash = password_hash(&hex::decode(salt).expect("decode fixture salt"));
        std::fs::write(
            &config,
            serde_json::json!({
                "host": PRIVATE_HOST,
                "username": "owner",
                "salt": salt,
                "password_hash": hash,
            })
            .to_string(),
        )
        .expect("write private site config in isolated directory");

        let child = Command::new(BIN)
            .arg("private")
            .arg("--config")
            .arg(&config)
            .current_dir(temp.path())
            .env("LAN_FILE_SHARE_HOME", temp.path())
            .env("HOST", "127.0.0.1")
            .env("PORT", port.to_string())
            .env_remove("AGENT_ADMIN_KEY")
            .env_remove("AGENT_DOWNLOAD_KEY")
            .env_remove("PUBLIC_DIR")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn private test server");
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .expect("build isolated HTTP client");
        let mut server = Self {
            child,
            base,
            client,
            _temp: temp,
        };
        wait_for_login_page(&mut server).await;
        server
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        cookie: Option<&str>,
        origin: Option<&str>,
    ) -> reqwest::Result<reqwest::Response> {
        self.request_with_headers(method, path, cookie, origin, PRIVATE_HOST, "https")
            .await
    }

    async fn request_with_headers(
        &self,
        method: Method,
        path: &str,
        cookie: Option<&str>,
        origin: Option<&str>,
        host: &str,
        forwarded_proto: &str,
    ) -> reqwest::Result<reqwest::Response> {
        let mut request = self
            .client
            .request(method, format!("{}{}", self.base, path))
            .header(HOST, host)
            .header("X-Forwarded-Proto", forwarded_proto);
        if let Some(cookie) = cookie {
            request = request.header(COOKIE, cookie);
        }
        if let Some(origin) = origin {
            request = request.header(ORIGIN, origin);
        }
        request.send().await
    }
}

#[tokio::test]
async fn private_site_requires_session_and_enforces_origin_and_logout() {
    let server = PrivateServer::new().await;

    for (path, destination) in [
        ("/manage", "/auth/login"),
        ("/agent", "/auth/login?to=agent"),
        ("/", "/auth/login?to=files"),
    ] {
        let response = server
            .request(Method::GET, path, None, None)
            .await
            .expect("request private page");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers().get(LOCATION).unwrap(), destination);
    }

    let insecure_login_page = server
        .request_with_headers(Method::GET, "/auth/login", None, None, PRIVATE_HOST, "http")
        .await
        .expect("request login page with insecure forwarded protocol");
    assert_eq!(insecure_login_page.status(), StatusCode::FORBIDDEN);
    let wrong_host_login_page = server
        .request_with_headers(
            Method::GET,
            "/auth/login",
            None,
            None,
            "other.example.test",
            "https",
        )
        .await
        .expect("request login page with wrong host");
    assert_eq!(wrong_host_login_page.status(), StatusCode::FORBIDDEN);

    for path in [
        "/api/files",
        "/api/local/admin-key",
        "/api/inbox",
        "/api/texts",
        "/api/agent/me",
        "/download/fixture.txt",
        "/received/fixture.txt",
    ] {
        let response = server
            .request(Method::GET, path, None, None)
            .await
            .expect("request protected private endpoint");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    let login_page = server
        .request(Method::GET, "/auth/login", None, None)
        .await
        .expect("request private login page");
    assert_eq!(login_page.status(), StatusCode::OK);

    let wrong_login = server
        .client
        .post(format!("{}/auth/login", server.base))
        .header(HOST, PRIVATE_HOST)
        .header("X-Forwarded-Proto", "https")
        .header(ORIGIN, PRIVATE_ORIGIN)
        .form(&[("username", "owner"), ("password", "incorrect password")])
        .send()
        .await
        .expect("submit wrong private login");
    assert_eq!(wrong_login.status(), StatusCode::UNAUTHORIZED);

    let login = server
        .client
        .post(format!("{}/auth/login?to=files", server.base))
        .header(HOST, PRIVATE_HOST)
        .header("X-Forwarded-Proto", "https")
        .header(ORIGIN, PRIVATE_ORIGIN)
        .form(&[("username", "owner"), ("password", PASSWORD)])
        .send()
        .await
        .expect("submit valid private login");
    assert_eq!(login.status(), StatusCode::SEE_OTHER);
    assert_eq!(login.headers().get(LOCATION).unwrap(), "/");
    let set_cookie = login
        .headers()
        .get(SET_COOKIE)
        .expect("successful login sets session cookie")
        .to_str()
        .expect("session cookie is valid header text");
    let cookie = set_cookie
        .split(';')
        .next()
        .expect("session cookie pair exists")
        .to_owned();
    assert!(cookie.starts_with("__Host-lfs_session="));
    assert!(set_cookie.to_ascii_lowercase().contains("; secure"));
    assert!(set_cookie.to_ascii_lowercase().contains("; httponly"));
    assert!(set_cookie
        .to_ascii_lowercase()
        .contains("; samesite=strict"));
    assert!(set_cookie.to_ascii_lowercase().contains("; path=/"));

    for path in [
        "/",
        "/manage",
        "/agent",
        "/api/local/admin-key",
        "/api/info",
    ] {
        let response = server
            .request(Method::GET, path, Some(&cookie), None)
            .await
            .expect("request private endpoint with session");
        assert!(response.status().is_success());
    }

    let cross_origin_write = server
        .request(
            Method::POST,
            "/api/texts",
            Some(&cookie),
            Some("https://attacker.example.test"),
        )
        .await
        .expect("submit cross-origin private write");
    assert_eq!(cross_origin_write.status(), StatusCode::FORBIDDEN);

    let write_without_origin = server
        .request(Method::POST, "/api/texts", Some(&cookie), None)
        .await
        .expect("submit private write without origin");
    assert_eq!(write_without_origin.status(), StatusCode::FORBIDDEN);

    let logout = server
        .request(
            Method::POST,
            "/auth/logout",
            Some(&cookie),
            Some(PRIVATE_ORIGIN),
        )
        .await
        .expect("log out private session");
    assert!(logout.status().is_success() || logout.status() == StatusCode::SEE_OTHER);
    let after_logout = server
        .request(Method::GET, "/manage", Some(&cookie), None)
        .await
        .expect("request private page using logged-out session");
    assert_eq!(after_logout.status(), StatusCode::SEE_OTHER);
    let after_logout_api = server
        .request(Method::GET, "/api/local/admin-key", Some(&cookie), None)
        .await
        .expect("request private API using logged-out session");
    assert_eq!(after_logout_api.status(), StatusCode::UNAUTHORIZED);

    for (name, value) in [
        ("X-Forwarded-User", "owner"),
        ("X-Remote-User", "owner"),
        ("X-Admin-Key", "owner"),
        ("Authorization", "Bearer owner"),
    ] {
        let response = server
            .client
            .get(format!("{}/api/local/admin-key", server.base))
            .header(HOST, PRIVATE_HOST)
            .header("X-Forwarded-Proto", "https")
            .header(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            )
            .send()
            .await
            .expect("request with forged identity header");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}
