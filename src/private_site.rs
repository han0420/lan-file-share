//! Single-owner mode. Only the explicit private server command installs this gate.
//! No HTTP headers or client IP address can grant owner privileges.
use anyhow::{ensure, Context, Result};
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::Router;
use rand::{rngs::OsRng, Rng};
use ring::pbkdf2;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

const COOKIE: &str = "__Host-lfs_session";
const SESSION_LIFE: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_SESSIONS: usize = 32;
const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    host: String,
    username: String,
    salt: String,
    password_hash: String,
}

pub struct PrivateSite {
    host: String,
    origin: String,
    username: String,
    salt: [u8; 16],
    verifier: [u8; 32],
    sessions: Mutex<HashMap<[u8; 32], Instant>>,
    attempts: Mutex<VecDeque<Instant>>,
    login_slot: Arc<Semaphore>,
}

#[derive(Clone)]
struct SiteOwner;

pub(crate) fn is_owner(req: &Request) -> bool {
    req.extensions().get::<SiteOwner>().is_some()
}

impl PrivateSite {
    pub fn load(path: &Path) -> Result<Self> {
        let settings: Settings =
            serde_json::from_slice(&std::fs::read(path).context("无法读取私有站点配置")?)
                .context("私有站点配置无效")?;
        let host = settings.host.to_ascii_lowercase();
        ensure!(
            host.contains('.')
                && host.len() <= 253
                && host.split('.').all(|label| !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')),
            "请指定 HTTPS 站点的完整域名"
        );
        ensure!(
            !settings.username.trim().is_empty() && settings.username.len() <= 100,
            "私有站点账户无效"
        );
        let mut salt = [0; 16];
        let mut verifier = [0; 32];
        hex::decode_to_slice(settings.salt, &mut salt).context("私有站点盐值无效")?;
        hex::decode_to_slice(settings.password_hash, &mut verifier).context("私有站点凭据无效")?;
        Ok(Self {
            origin: format!("https://{host}"),
            host,
            username: settings.username,
            salt,
            verifier,
            sessions: Mutex::default(),
            attempts: Mutex::default(),
            login_slot: Arc::new(Semaphore::new(1)),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn protect(self, router: Router) -> Router {
        router.layer(middleware::from_fn_with_state(Arc::new(self), gate))
    }

    fn accepts_origin(&self, req: &Request) -> bool {
        // Require the expected virtual host as well as HTTPS at the proxy. A raw
        // port connection must never receive a password prompt for a different host.
        let headers = req.headers();
        if headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(self.host.as_str())
            || headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                != Some("https")
        {
            return false;
        }
        let write = !matches!(*req.method(), Method::GET | Method::HEAD);
        if let Some(origin) = headers.get(header::ORIGIN) {
            if origin.as_bytes() != self.origin.as_bytes() {
                return false;
            }
        } else if write {
            return false;
        }
        !write
            || headers
                .get("sec-fetch-site")
                .is_none_or(|v| v == "same-origin" || v == "none")
    }

    fn fresh_session(&self, previous: Option<[u8; 32]>) -> String {
        let token = hex::encode(OsRng.gen::<[u8; 32]>());
        let mut sessions = self.sessions.lock().unwrap();
        let now = Instant::now();
        sessions.retain(|k, expiry| *expiry > now && Some(*k) != previous);
        if sessions.len() >= MAX_SESSIONS {
            if let Some(key) = sessions
                .iter()
                .min_by_key(|(_, exp)| **exp)
                .map(|(key, _)| *key)
            {
                sessions.remove(&key);
            }
        }
        sessions.insert(Sha256::digest(token.as_bytes()).into(), now + SESSION_LIFE);
        token
    }

    fn authenticated(&self, key: &[u8; 32]) -> bool {
        self.sessions
            .lock()
            .unwrap()
            .get(key)
            .is_some_and(|expiry| *expiry > Instant::now())
    }

    fn allow_attempt(&self) -> bool {
        // Bound requests across the whole instance, independent of untrusted forwarding headers.
        let now = Instant::now();
        let mut attempts = self.attempts.lock().unwrap();
        while attempts
            .front()
            .is_some_and(|time| now.duration_since(*time) >= Duration::from_secs(60))
        {
            attempts.pop_front();
        }
        if attempts.len() >= 15 {
            return false;
        }
        attempts.push_back(now);
        true
    }

    async fn login(self: &Arc<Self>, req: Request, previous: Option<[u8; 32]>) -> Response {
        let dest = match req.uri().query() {
            Some("to=agent") => "/agent#manage",
            Some("to=files") => "/",
            _ => "/manage",
        };
        if req.method() == Method::GET {
            return if previous.is_some_and(|key| self.authenticated(&key)) {
                Redirect::to(dest).into_response()
            } else {
                login_page(StatusCode::OK, "")
            };
        }
        if req.method() != Method::POST {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        if req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .is_none_or(|v| v.split(';').next() != Some("application/x-www-form-urlencoded"))
        {
            return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
        }
        let Ok(Ok(body)) =
            tokio::time::timeout(Duration::from_secs(8), to_bytes(req.into_body(), 2048)).await
        else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let mut username = String::new();
        let mut password = Zeroizing::new(String::new());
        for (key, value) in url::form_urlencoded::parse(&body) {
            match key.as_ref() {
                "username" => username = value.into_owned(),
                "password" => *password = value.into_owned(),
                _ => {}
            }
        }
        let Ok(permit) = self.login_slot.clone().try_acquire_owned() else {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        };
        if !self.allow_attempt() {
            return login_page(
                StatusCode::TOO_MANY_REQUESTS,
                "登录尝试过多，请稍等一分钟。",
            );
        }
        let site = self.clone();
        let verified = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            pbkdf2::verify(
                pbkdf2::PBKDF2_HMAC_SHA256,
                ITERATIONS,
                &site.salt,
                password.as_bytes(),
                &site.verifier,
            )
            .is_ok()
                && !password.is_empty()
                && username == site.username
        })
        .await
        .unwrap_or(false);
        if !verified {
            return login_page(StatusCode::UNAUTHORIZED, "账号或密码错误，请重试。");
        }
        let token = self.fresh_session(previous);
        with_cookie(Redirect::to(dest), &token, SESSION_LIFE.as_secs())
    }
}

fn session_key(req: &Request) -> Option<[u8; 32]> {
    let mut found = None;
    for field in req.headers().get_all(header::COOKIE) {
        for pair in field.to_str().ok()?.split(';') {
            if let Some((COOKIE, token)) = pair.trim().split_once('=') {
                if found.is_some()
                    || token.len() != 64
                    || !token.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return None;
                }
                found = Some(Sha256::digest(token.as_bytes()).into());
            }
        }
    }
    found
}

fn with_cookie(redirect: Redirect, token: &str, lifetime: u64) -> Response {
    let mut response = redirect.into_response();
    let cookie =
        format!("{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={lifetime}");
    response
        .headers_mut()
        .insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    response
}

fn login_page(status: StatusCode, message: &str) -> Response {
    let html = include_str!("private_login.html").replace("{{message}}", message);
    let mut res = (status, Html(html)).into_response();
    res.headers_mut().insert("content-security-policy", HeaderValue::from_static(
        "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"));
    res
}

async fn gate(State(site): State<Arc<PrivateSite>>, mut req: Request, next: Next) -> Response {
    let key = session_key(&req);
    let mut response = if !site.accepts_origin(&req) {
        StatusCode::FORBIDDEN.into_response()
    } else if req.uri().path() == "/auth/login" {
        site.login(req, key).await
    } else if req.uri().path() == "/auth/logout" && req.method() == Method::POST {
        if let Some(k) = key {
            site.sessions.lock().unwrap().remove(&k);
        }
        let mut result = with_cookie(Redirect::to("/auth/login"), "", 0);
        result.headers_mut().insert(
            "clear-site-data",
            HeaderValue::from_static("\"cache\", \"storage\""),
        );
        result
    } else if key.is_some_and(|k| site.authenticated(&k)) {
        req.extensions_mut().insert(SiteOwner);
        next.run(req).await
    } else {
        match (req.method(), req.uri().path()) {
            (&Method::GET, "/") => Redirect::to("/auth/login?to=files").into_response(),
            (&Method::GET, "/agent") => Redirect::to("/auth/login?to=agent").into_response(),
            (&Method::GET, "/manage") => Redirect::to("/auth/login").into_response(),
            _ => (
                StatusCode::UNAUTHORIZED,
                axum::Json(serde_json::json!({"error":"请先登录私有站点。"})),
            )
                .into_response(),
        }
    };
    let h = response.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("same-origin"));
    h.insert(
        "strict-transport-security",
        HeaderValue::from_static("max-age=31536000"),
    );
    response
}
