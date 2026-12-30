use crate::error::{AppError, AppResult};
use crate::http_common::{
    created_json, format_size, is_local_request, ok_json, parse_query, query_first,
    read_body_limited, serve_file_response, text_response,
};
use crate::private_site::is_owner;
use crate::state::{now_iso, safe_filename, AppState};
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use rust_embed::RustEmbed;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::Path as FsPath;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::io::AsyncWriteExt;

#[derive(RustEmbed)]
#[folder = "public/"]
struct Assets;

fn can_manage(request: &Request, addr: SocketAddr) -> bool {
    is_owner(request) || is_local_request(request.headers(), addr)
}

const CSP: &str = "default-src 'self'; style-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

fn content_etag(bytes: &[u8]) -> String {
    let mut hash = sha2::Sha256::new();
    use sha2::Digest;
    hash.update(bytes);
    let hex = hex::encode(hash.finalize());
    format!("W/\"{:x}-{}\"", bytes.len(), &hex[..16])
}

fn static_content_type(path: &str) -> &'static str {
    match path {
        "/" | "/manage" | "/agent" => "text/html; charset=utf-8",
        "/style.css" | "/agent.css" => "text/css; charset=utf-8",
        "/app.js" | "/agent.js" | "/manage.js" => "text/javascript; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn static_file_name(path: &str) -> Option<&'static str> {
    match path {
        "/" => Some("index.html"),
        "/manage" => Some("manage.html"),
        "/agent" => Some("agent.html"),
        "/style.css" => Some("style.css"),
        "/app.js" => Some("app.js"),
        "/agent.js" => Some("agent.js"),
        "/agent.css" => Some("agent.css"),
        "/manage.js" => Some("manage.js"),
        _ => None,
    }
}

pub async fn serve_static_or_404(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    let method = request.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return text_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            "页面不存在。",
        );
    }
    let path = request.uri().path().to_string();
    if path == "/manage" && !can_manage(&request, addr) {
        return text_response(
            StatusCode::FORBIDDEN,
            "text/plain; charset=utf-8",
            "管理页只允许在运行服务的电脑上打开。",
        );
    }
    if path == "/agent/client.mjs" {
        let notice = "Rust 版本 CLI 已合并到单二进制：lan-file-share agent --profile <独立文件> <命令>\n用法：lan-file-share agent --profile ./agent-profile.json join <服务根地址>\n完整协议见 /agent/doc。";
        return text_response(StatusCode::OK, "text/plain; charset=utf-8", notice);
    }
    let Some(file_name) = static_file_name(&path) else {
        return text_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            "页面不存在。",
        );
    };
    let bytes: Vec<u8> = match &state.cfg.public_dir {
        Some(dir) => match tokio::fs::read(dir.join(file_name)).await {
            Ok(data) => data,
            Err(_) => {
                return text_response(
                    StatusCode::NOT_FOUND,
                    "text/plain; charset=utf-8",
                    "页面不存在。",
                )
            }
        },
        None => match Assets::get(file_name) {
            Some(file) => file.data.into_owned(),
            None => {
                return text_response(
                    StatusCode::NOT_FOUND,
                    "text/plain; charset=utf-8",
                    "页面不存在。",
                )
            }
        },
    };
    let bytes = if file_name.ends_with(".html")
        && (is_owner(&request) || state.cfg.max_upload_bytes != 1024 * 1024 * 1024)
    {
        let private = if is_owner(&request) {
            " data-private-site=\"true\""
        } else {
            ""
        };
        let limit = state.cfg.max_upload_bytes;
        String::from_utf8_lossy(&bytes)
            .replacen(
                "<body>",
                &format!("<body{private} data-upload-limit=\"{limit}\">"),
                1,
            )
            .replace(
                "单个文件最大 1 GB",
                &format!("单个文件最大 {}", format_size(limit)),
            )
            .into_bytes()
    } else {
        bytes
    };
    let etag = content_etag(&bytes);
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, static_content_type(&path))
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", CSP)
        .header(header::ETAG, etag.clone());
    if let Some(inm) = request
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
    {
        if inm == etag {
            return builder
                .status(StatusCode::NOT_MODIFIED)
                .body(Body::empty())
                .unwrap();
        }
    }
    builder = builder
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .status(StatusCode::OK);
    if method == Method::HEAD {
        return builder.body(Body::empty()).unwrap();
    }
    builder.body(Body::from(bytes)).unwrap()
}

fn now_iso_from_system(time: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Utc> = time.into();
    dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn is_upload_temp(name: &str) -> bool {
    const PREFIX: &str = ".upload-";
    if cfg!(windows) {
        name.get(..PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PREFIX))
    } else {
        name.starts_with(PREFIX)
    }
}

// Only shared files and inbox items use client filenames as filesystem paths.
// Work attachments are stored by digest and retain their original display names.
fn public_upload_name(raw: &str) -> Option<String> {
    let name = safe_filename(raw)?;
    #[cfg(windows)]
    let name = {
        let mut name = name
            .trim_end_matches([' ', '.'])
            .replace(['<', '>', ':', '"', '|', '?', '*'], "_");
        let device = name.split('.').next()?.trim_end().to_ascii_uppercase();
        let numbered = device
            .strip_prefix("COM")
            .or_else(|| device.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            });
        if numbered
            || matches!(
                device.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
        {
            name.insert(0, '_');
        }
        if name.is_empty() || name.encode_utf16().count() > 255 {
            return None;
        }
        name
    };
    (!is_upload_temp(&name)).then_some(name)
}

fn existing_public_name(raw: &str) -> Option<String> {
    // Never redirect a download or deletion to a different, normalized filename.
    public_upload_name(raw).filter(|name| name == raw)
}

pub async fn list_files_in(directory: &FsPath, url_prefix: &str) -> AppResult<Vec<Value>> {
    let mut entries = match tokio::fs::read_dir(directory).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let file_type = entry.file_type().await?;
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if is_upload_temp(&name) {
            continue;
        }
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        let updated = metadata
            .modified()
            .map(now_iso_from_system)
            .unwrap_or_else(|_| now_iso());
        files.push(json!({
            "name": name,
            "bytes": metadata.len(),
            "updatedAt": updated,
            "url": format!("{url_prefix}{}", crate::state::percent_encode_component(&name)),
        }));
    }
    files.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or("")
            .cmp(b["name"].as_str().unwrap_or(""))
    });
    Ok(files)
}

pub async fn directory_usage(directory: &FsPath) -> AppResult<(u64, u64)> {
    let mut entries = match tokio::fs::read_dir(directory).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(error) => return Err(error.into()),
    };
    let mut files = 0u64;
    let mut bytes = 0u64;
    while let Some(entry) = entries.next_entry().await? {
        let Ok(file_type) = entry.file_type().await else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if is_upload_temp(&name) {
            continue;
        }
        files += 1;
        if let Ok(metadata) = entry.metadata().await {
            bytes += metadata.len();
        }
    }
    Ok((files, bytes))
}

pub async fn get_files(State(state): State<Arc<AppState>>) -> AppResult<Response> {
    Ok(ok_json(
        json!({ "files": list_files_in(&state.cfg.shared_dir, "/download/").await? }),
    ))
}

pub async fn get_inbox(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    if !can_manage(&request, addr) {
        return Err(AppError::forbidden("收件箱只允许从本机管理页查看。"));
    }
    Ok(ok_json(
        json!({ "files": list_files_in(&state.cfg.inbox_dir, "/received/").await? }),
    ))
}

struct Quota {
    max_bytes: u64,
    max_files: i64,
}

fn save_with_unique_name(
    mut temp: tempfile::TempPath,
    original: &str,
    dir: &FsPath,
) -> AppResult<String> {
    let parsed = FsPath::new(original);
    let stem = parsed
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| original.to_string());
    let ext = parsed
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for index in 1..=10000u32 {
        let candidate = if index == 1 {
            original.to_string()
        } else {
            format!("{stem} ({index}){ext}")
        };
        #[cfg(windows)]
        if candidate.encode_utf16().count() > 255 {
            return Err(AppError::bad_request(
                "重名后文件名过长，请缩短文件名再上传。",
            ));
        }
        // Same-directory, no-replace move on Windows, including exFAT and FAT32.
        // A collision returns the original temporary file for the next attempt.
        match temp.persist_noclobber(dir.join(&candidate)) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                temp = error.path;
            }
            Err(error) => return Err(error.error.into()),
        }
    }
    Err(AppError::internal("Could not create a unique filename."))
}

async fn upload_shared(
    state: Arc<AppState>,
    addr: SocketAddr,
    request: Request,
    dir: std::path::PathBuf,
    local_only: bool,
    quota: Quota,
) -> AppResult<Response> {
    if local_only && !can_manage(&request, addr) {
        return Err(AppError::forbidden("此上传入口只能从本机管理页使用。"));
    }
    let (parts, body) = request.into_parts();
    let query = parse_query(parts.uri.query());
    let file_name = query_first(&query, "name")
        .and_then(public_upload_name)
        .ok_or_else(|| AppError::bad_request("文件名无效或过长，请重命名后再上传。"))?;

    let (before_files, before_bytes) = directory_usage(&dir).await?;
    if before_files as i64 >= quota.max_files {
        return Err(AppError::conflict(format!(
            "文件数量已达上限（{} 个），请先在管理页清理旧文件。",
            quota.max_files
        )));
    }
    let remaining = quota.max_bytes.saturating_sub(before_bytes);
    if remaining == 0 {
        return Err(AppError::payload_too_large(format!(
            "存储配额已满（上限 {}），请先在管理页清理旧文件。",
            format_size(quota.max_bytes)
        )));
    }
    let declared = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if declared.is_some_and(|value| value > state.cfg.max_upload_bytes) {
        return Err(AppError::payload_too_large(format!(
            "单个文件不能超过 {}。",
            format_size(state.cfg.max_upload_bytes)
        )));
    }
    if declared.is_some_and(|value| value > remaining) {
        return Err(AppError::payload_too_large(format!(
            "剩余存储空间不足（配额上限 {}）。",
            format_size(quota.max_bytes)
        )));
    }
    let byte_limit = state.cfg.max_upload_bytes.min(remaining);
    let quota_limited = remaining < state.cfg.max_upload_bytes;
    let upload_dir = dir.clone();
    let (file, temp_path) = tokio::task::spawn_blocking(move || {
        tempfile::Builder::new()
            .prefix(".upload-")
            .tempfile_in(upload_dir)
    })
    .await
    .map_err(std::io::Error::other)??
    .into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut received = 0u64;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| AppError::bad_request("上传失败，请重试。"))?;
        received += chunk.len() as u64;
        if received > byte_limit {
            return Err(if quota_limited {
                AppError::payload_too_large(format!(
                    "存储配额不足。（上限 {}）",
                    format_size(quota.max_bytes)
                ))
            } else {
                AppError::payload_too_large(format!(
                    "单个文件不能超过 {}。",
                    format_size(state.cfg.max_upload_bytes)
                ))
            });
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    drop(file);
    let upload_dir = dir.clone();
    let saved_name = tokio::task::spawn_blocking(move || {
        save_with_unique_name(temp_path, &file_name, &upload_dir)
    })
    .await
    .map_err(std::io::Error::other)??;
    let (after_files, after_bytes) = directory_usage(&dir).await?;
    if after_files as i64 > quota.max_files || after_bytes > quota.max_bytes {
        let _ = tokio::fs::remove_file(dir.join(&saved_name)).await;
        return Err(if after_files as i64 > quota.max_files {
            AppError::conflict(format!(
                "文件数量已达上限（{} 个），请先在管理页清理旧文件。",
                quota.max_files
            ))
        } else {
            AppError::payload_too_large(format!(
                "存储配额已满（上限 {}），请先在管理页清理旧文件。",
                format_size(quota.max_bytes)
            ))
        });
    }
    Ok(created_json(
        json!({ "name": saved_name, "bytes": received }),
    ))
}

pub async fn put_files(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    let peer = crate::http_common::peer_ip(addr);
    state.check_rate(
        "upload",
        &peer,
        state.cfg.public_upload_rate_max,
        Duration::from_secs(60),
    )?;
    upload_shared(
        state.clone(),
        addr,
        request,
        state.cfg.shared_dir.clone(),
        true,
        Quota {
            max_bytes: state.cfg.shared_max_bytes,
            max_files: state.cfg.shared_max_files,
        },
    )
    .await
}

pub async fn put_inbox(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    let peer = crate::http_common::peer_ip(addr);
    state.check_rate(
        "upload",
        &peer,
        state.cfg.public_upload_rate_max,
        Duration::from_secs(60),
    )?;
    upload_shared(
        state.clone(),
        addr,
        request,
        state.cfg.inbox_dir.clone(),
        false,
        Quota {
            max_bytes: state.cfg.inbox_max_bytes,
            max_files: state.cfg.inbox_max_files,
        },
    )
    .await
}

pub async fn delete_shared(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
    inbox: bool,
) -> AppResult<Response> {
    if !can_manage(&request, addr) {
        return Err(AppError::forbidden("文件只能从本机管理页移除。"));
    }
    let dir = if inbox {
        state.cfg.inbox_dir.clone()
    } else {
        state.cfg.shared_dir.clone()
    };
    let query = parse_query(request.uri().query());
    if query_first(&query, "all") == Some("1") {
        let mut removed = 0u64;
        let mut entries = tokio::fs::read_dir(&dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let file_type = entry.file_type().await?;
            if !file_type.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if is_upload_temp(&name) {
                continue;
            }
            match tokio::fs::remove_file(entry.path()).await {
                Ok(()) => removed += 1,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        return Ok(ok_json(json!({ "removed": removed })));
    }
    if let Some(days_raw) = query_first(&query, "olderThanDays") {
        let days: f64 = days_raw
            .parse()
            .ok()
            .filter(|value: &f64| value.is_finite() && *value > 0.0)
            .ok_or_else(|| AppError::bad_request("清理天数必须大于 0。"))?;
        let cutoff = SystemTime::now() - Duration::from_secs_f64(days * 86400.0);
        let mut removed = 0u64;
        let mut removed_bytes = 0u64;
        let mut entries = tokio::fs::read_dir(&dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let file_type = entry.file_type().await?;
            if !file_type.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if is_upload_temp(&name) {
                continue;
            }
            let Ok(metadata) = entry.metadata().await else {
                continue;
            };
            let Ok(modified) = metadata.modified() else {
                continue;
            };
            if modified >= cutoff {
                continue;
            }
            match tokio::fs::remove_file(entry.path()).await {
                Ok(()) => {
                    removed += 1;
                    removed_bytes += metadata.len();
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        return Ok(ok_json(
            json!({ "removed": removed, "bytes": removed_bytes }),
        ));
    }
    let name = query_first(&query, "name")
        .and_then(existing_public_name)
        .ok_or_else(|| AppError::bad_request("文件名无效。"))?;
    let path = dir.join(&name);
    let metadata = tokio::fs::symlink_metadata(&path).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            AppError::not_found("没有找到这个共享文件。")
        } else {
            error.into()
        }
    })?;
    if !metadata.is_file() {
        return Err(AppError::not_found("没有找到这个共享文件。"));
    }
    tokio::fs::remove_file(&path).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            AppError::not_found("没有找到这个共享文件。")
        } else {
            error.into()
        }
    })?;
    Ok(ok_json(json!({ "name": name })))
}

pub async fn delete_files(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    delete_shared(State(state), ConnectInfo(addr), request, false).await
}

pub async fn delete_inbox(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    delete_shared(State(state), ConnectInfo(addr), request, true).await
}

pub async fn download_shared(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    request: Request,
) -> AppResult<Response> {
    download_handler(&state, &name, &state.cfg.shared_dir, false, request).await
}

pub async fn download_inbox(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Path(name): Path<String>,
    request: Request,
) -> AppResult<Response> {
    if !can_manage(&request, addr) {
        return Err(AppError::forbidden("收件箱仅允许在运行服务的电脑上访问。"));
    }
    download_handler(&state, &name, &state.cfg.inbox_dir, true, request).await
}

async fn download_handler(
    _state: &AppState,
    raw_name: &str,
    dir: &FsPath,
    _local_only: bool,
    request: Request,
) -> AppResult<Response> {
    let file_name = existing_public_name(raw_name)
        .ok_or_else(|| AppError::not_found("没有找到这个共享文件。"))?;
    let path = dir.join(&file_name);
    let metadata = match tokio::fs::metadata(&path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::not_found("没有找到这个共享文件。"));
        }
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() {
        return Err(AppError::not_found("没有找到这个共享文件。"));
    }
    serve_file_response(request.method(), request.headers(), &path, &file_name).await
}

pub async fn get_info(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    if !can_manage(&request, addr) {
        return Err(AppError::forbidden("仅本机管理页可查看服务地址。"));
    }
    let addresses = if is_owner(&request) {
        Vec::new()
    } else {
        crate::http_common::lan_addresses(&state.cfg.host)
    };
    let disk = fs2::total_space(&state.cfg.data_dir).ok().map(|total| {
        let free = fs2::available_space(&state.cfg.data_dir).unwrap_or(0);
        json!({ "totalBytes": total, "freeBytes": free })
    });
    let (shared_files, shared_bytes) = directory_usage(&state.cfg.shared_dir).await?;
    let (inbox_files, inbox_bytes) = directory_usage(&state.cfg.inbox_dir).await?;
    Ok(ok_json(json!({
        "port": state.cfg.port,
        "addresses": addresses.into_iter().map(|(name, address)| json!({ "interfaceName": name, "address": address })).collect::<Vec<_>>(),
        "sharedDirectory": state.cfg.shared_dir,
        "inboxDirectory": state.cfg.inbox_dir,
        "disk": disk,
        "storage": {
            "shared": { "files": shared_files, "bytes": shared_bytes },
            "inbox": { "files": inbox_files, "bytes": inbox_bytes },
            "limits": {
                "maxUploadBytes": state.cfg.max_upload_bytes,
                "sharedMaxBytes": state.cfg.shared_max_bytes,
                "sharedMaxFiles": state.cfg.shared_max_files,
                "inboxMaxBytes": state.cfg.inbox_max_bytes,
                "inboxMaxFiles": state.cfg.inbox_max_files,
            }
        }
    })))
}

pub async fn get_local_admin_key(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    // Never expose the key through the browser's automatic prefill endpoint.
    // Remote administrators may still submit a key manually to /api/agent/me
    // when ALLOW_REMOTE_ADMIN=1; this endpoint stays local-source-only so an
    // anonymous public visitor cannot fetch the high-privilege credential.
    if !is_owner(&request) && !is_local_request(request.headers(), addr) {
        return Err(AppError::forbidden(
            "管理密钥自动获取仅允许本机来源使用，请手动输入密钥。",
        ));
    }
    Ok(ok_json(json!({ "key": state.admin_key })))
}

pub async fn get_texts(State(state): State<Arc<AppState>>) -> AppResult<Response> {
    let rows = sqlx::query("SELECT id, text, created_at FROM shared_texts ORDER BY created_at DESC, rowid DESC LIMIT 100")
        .fetch_all(&state.db)
        .await?;
    let mut texts = Vec::new();
    for row in rows {
        use sqlx::Row;
        texts.push(json!({
            "id": row.try_get::<String, _>("id")?,
            "text": row.try_get::<String, _>("text")?,
            "createdAt": row.try_get::<String, _>("created_at")?,
        }));
    }
    Ok(ok_json(json!({ "texts": texts })))
}

pub async fn post_text(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    let peer = crate::http_common::peer_ip(addr);
    state.check_rate(
        "text",
        &peer,
        state.cfg.public_text_rate_max,
        Duration::from_secs(60),
    )?;
    let (parts, body) = request.into_parts();
    let bytes = read_body_limited(body, state.cfg.max_text_bytes + 1024).await?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| AppError::bad_request("请求内容不是有效 JSON。"))?;
    let body_map = value
        .as_object()
        .ok_or_else(|| AppError::bad_request("请提交 JSON 对象。"))?;
    let text = body_map
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| AppError::bad_request("请先输入要共享的文字。"))?;
    if text.len() > state.cfg.max_text_bytes {
        return Err(AppError::payload_too_large("单条文字不能超过 64 KB。"));
    }
    let _ = parts;
    let id = uuid::Uuid::new_v4().to_string();
    let created_at = now_iso();
    let mut tx = state.db.begin().await?;
    sqlx::query("INSERT INTO shared_texts (id, text, created_at) VALUES (?, ?, ?)")
        .bind(&id)
        .bind(&text)
        .bind(&created_at)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM shared_texts WHERE id NOT IN (SELECT id FROM shared_texts ORDER BY created_at DESC, rowid DESC LIMIT ?)")
        .bind(state.cfg.max_text_entries)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(created_json(
        json!({ "entry": { "id": id, "text": text, "createdAt": created_at } }),
    ))
}

pub async fn delete_texts(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
) -> AppResult<Response> {
    if !can_manage(&request, addr) {
        return Err(AppError::forbidden("共享文字只能从本机管理页删除。"));
    }
    let query = parse_query(request.uri().query());
    if query_first(&query, "all") == Some("1") {
        let result = sqlx::query("DELETE FROM shared_texts")
            .execute(&state.db)
            .await?;
        return Ok(ok_json(json!({ "removed": result.rows_affected() })));
    }
    let id = query_first(&query, "id")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::not_found("没有找到这条共享文字。"))?;
    let result = sqlx::query("DELETE FROM shared_texts WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::not_found("没有找到这条共享文字。"));
    }
    Ok(ok_json(json!({ "id": id })))
}
